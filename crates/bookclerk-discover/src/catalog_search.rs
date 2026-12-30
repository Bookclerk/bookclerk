//! Multi-storefront catalog search for Discover.
//!
//! Search is a **non-personalized catalog browser**: fan out one page per
//! storefront, merge hits of one recording (shared ISBN or ASIN, or one
//! expression in the shared listing pool; never by title), apply server-side include/exclude filters (with
//! over-fetch), then return a page envelope + opaque cursor. Personalized
//! ranking stays on Discover shelves.

use bookclerk_config::task::JoinSetExt as _;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bookclerk_source::{
    CatalogHit, CatalogSearchField, CatalogSearchOpts, CatalogSearchSort, CatalogSortDir,
    ContentSource, SourceRegistry,
};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use tokio::task::JoinSet;
use tokio::time::{timeout, timeout_at, Instant};

use crate::candidates::{hit_to_candidate, same_recording_key, StorefrontCandidate};
use crate::error::Result;
use crate::identity::{merge_candidate_metadata, push_edition, StoreEdition};
use crate::ttl_cache::TtlCache;

/// Cap a single storefront so one slow guest cannot burn the whole search budget.
/// Keep this under the daemon `/api/discover/search` wall clock so parallel
/// stores finish before the handler times out.
const PER_SOURCE_SEARCH_TIMEOUT: Duration = Duration::from_millis(7_000);

/// How long one page may spend asking the stores, over every round. A later
/// round, needed when filters drop most of the first, gets what is left, so
/// a slow store never costs the answer to the ones that were quick: the
/// daemon's wall clock leaves room for the enrichment after it.
const SEARCH_FETCH_BUDGET: Duration = Duration::from_millis(10_000);

/// After rank/truncate, enrich lean ISBN-bearing rows via Libro `catalog_detail`
/// (genres, narrators, abridged, …) without N+1 inside each store search.
const PAGE_ENRICH_TIMEOUT: Duration = Duration::from_millis(3_500);
/// Max concurrent Libro `catalog_detail` fetches while filling lean search-page rows.
const PAGE_ENRICH_CONCURRENCY: usize = 6;

/// Max over-fetch rounds when filters starve a page.
const MAX_OVERFETCH_ITERS: usize = 3;

/// Prefix for opaque server-side cursors (`s1:<uuid>`). Pending leftovers are
/// stored in-process so the wire token stays short — embedding full candidates
/// in a GET `?cursor=` hex blob overflows URI limits (HTTP 414) on broad queries.
const CURSOR_TOKEN_PREFIX: &str = "s1:";

/// How long a search cursor may sit idle between "load more" requests.
const CURSOR_TTL: Duration = Duration::from_secs(30 * 60);

/// Cap concurrent in-flight / paused search cursors.
const CURSOR_CACHE_CAP: usize = 256;

/// Process-wide TTL cache of opaque `s1:` search cursors (30 min idle, 256 entries).
fn cursor_cache() -> &'static TtlCache<SearchCursorV1> {
    static CACHE: OnceLock<TtlCache<SearchCursorV1>> = OnceLock::new();
    CACHE.get_or_init(|| TtlCache::new(CURSOR_TTL, CURSOR_CACHE_CAP))
}

/// One autocomplete / results-page hit (possibly spanning multiple storefronts).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct CatalogSearchHit {
    /// Stable map key for this work (`isbn:…`, `asin:…`, or soft title+author).
    #[schema(example = "isbn:9780441478125")]
    pub work_key: String,
    /// Display title as shown on the storefront or library card.
    #[schema(example = "The Left Hand of Darkness")]
    pub title: String,
    /// Comma-separated author names when the storefront provides them.
    #[schema(example = "Ursula K. Le Guin")]
    pub authors: Option<String>,
    /// Comma-separated narrator names when known.
    #[schema(example = "George Guidall")]
    pub narrators: Option<String>,
    /// Series name when the title belongs to a named series.
    #[schema(example = "Hainish Cycle")]
    pub series: Option<String>,
    /// Position within the series (e.g. `1`, `1.5`) when known.
    #[serde(default)]
    #[schema(example = "4")]
    pub series_index: Option<String>,
    /// Audible / Amazon ASIN when this edition is sold on Audible.
    #[schema(example = "B002V0QK4C")]
    pub asin: Option<String>,
    /// Canonical ISBN-13 (or ISBN-10 normalized) when published.
    #[schema(example = "9780441478125")]
    pub isbn: Option<String>,
    /// HTTPS URL for cover art when the catalog exposes one.
    #[serde(default)]
    #[schema(example = "https://images.example.com/covers/9780441478125.jpg")]
    pub cover_url: Option<String>,
    /// Same-origin path of this cover's processed images, set by the daemon
    /// when `cover_url` is an `https` URL. Append `/128`
    /// (thumbnail), `/360` (card) or `/full`, so a client can show covers
    /// without loading `cover_url` from another site.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(
        example = "/api/covers/aHR0cHM6Ly9pbWFnZXMuZXhhbXBsZS5jb20vYy5qcGc.q2fW1n4bJm0Rg9xV3kTzPA"
    )]
    pub cover_path: Option<String>,
    /// How well the book goes with the caller's taste, 0 to 100, as its
    /// shelves rank it; absent when that is not known. Set when the result is
    /// served, never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taste_match: Option<bookclerk_library::MatchPercent>,
    /// Per-storefront edition ids that collapsed into this work card.
    pub store_editions: Vec<StoreEdition>,
    /// Storefronts that matched (deduped source ids).
    #[schema(example = json!(["libro", "chirp"]))]
    pub sources: Vec<String>,
    /// Optional subtitle when the catalog distinguishes it from the title.
    #[serde(default)]
    #[schema(example = "A Hainish Novel")]
    pub subtitle: Option<String>,
    /// Publisher or storefront synopsis; may be truncated for embeddings.
    #[serde(default)]
    #[schema(
        example = "An envoy to the planet Gethen must win the trust of a people who have no fixed gender."
    )]
    pub description: Option<String>,
    /// Publisher imprint as reported by the catalog.
    #[serde(default)]
    #[schema(example = "Blackstone Publishing")]
    pub publisher: Option<String>,
    /// Audiobook runtime in whole minutes when known.
    #[serde(default)]
    #[schema(example = 560)]
    pub length_minutes: Option<i64>,
    /// Publication date string from the catalog (ISO or storefront format).
    #[serde(default)]
    #[schema(example = "2005-06-21")]
    pub published_at: Option<String>,
    /// Genre labels from the catalog (comma-separated when multiple).
    #[serde(default)]
    #[schema(example = "Science Fiction, Classics")]
    pub genres: Option<String>,
    /// BCP-47 / storefront language code (`en`, `de`, …) when known.
    #[serde(default)]
    #[schema(example = "en")]
    pub language: Option<String>,
    /// When `Some(true)`, the edition is marked abridged by the storefront.
    #[serde(default)]
    #[schema(example = false)]
    pub is_abridged: Option<bool>,
    /// When `Some(true)`, a storefront marks the edition explicit (adult)
    /// content; `None` when none said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = false)]
    pub is_explicit: Option<bool>,
    /// Aggregate listener rating on the storefront's scale when known.
    #[serde(default)]
    #[schema(example = 4.5)]
    pub rating_overall: Option<f64>,
    /// Number of ratings backing [`Self::rating_overall`] when known.
    #[serde(default)]
    #[schema(example = 12840)]
    pub rating_count: Option<i64>,
    /// Catalog list/deal price in cents when the storefront provided it.
    #[serde(default)]
    #[schema(example = 2499)]
    pub price_cents: Option<i64>,
    /// Buy / open-in-store links with optional member vs list pricing.
    #[serde(default)]
    pub purchase_hints: Vec<crate::purchase::PurchaseHint>,
    /// Branches of this library that currently list this title, matched
    /// through a store listing the library already holds. Filled by the
    /// daemon after the search.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_through: Vec<crate::availability::BranchAvailability>,
    /// Whether the library already holds this edition or another edition
    /// of the book; absent when it holds neither. Filled by the daemon
    /// after the search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "this_edition")]
    pub in_library: Option<crate::library_copy::LibraryCopy>,
    /// The library work this hit is a copy of, when the library holds that
    /// work (whichever edition), so the hit's dialog can open the library's
    /// own record. Filled by the daemon after the search.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "0e9a4b2c-6d1f-4a8e-b3c5-7f2d1e0a9b84")]
    pub library_work_id: Option<String>,
    /// The languages the library holds that work in (normalized codes):
    /// each held edition's own language and every language its stored
    /// audio reads in, so a book held only as a second-language stream of
    /// another file shows here. Empty when the work is not held or no
    /// language is known. Filled by the daemon after the search.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(example = json!(["en", "de"]))]
    pub library_languages: Vec<String>,
}

/// Paged catalog-search response.
#[derive(Debug, Clone, Serialize, Deserialize, utoipa::ToSchema)]
pub struct CatalogSearchPage {
    /// Ordered collection of child entries for this response.
    pub items: Vec<CatalogSearchHit>,
    /// Maximum number of items returned in this page.
    #[schema(example = 20)]
    pub page_size: usize,
    /// When true, another page is available via [`Self::next_cursor`].
    #[schema(example = true)]
    pub has_more: bool,
    /// Opaque cursor for the next page; omit or `None` when exhausted.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "s1:4f1c9e2a-7b3d-4c8e-9a6f-0d2b1e3c5a7f")]
    pub next_cursor: Option<String>,
    /// Sort field applied to the merged result set.
    #[schema(example = "relevance")]
    pub sort: String,
    /// Ascending or descending order for [`Self::sort`].
    #[serde(default)]
    #[schema(example = "desc")]
    pub sort_dir: String,
    /// The ids of the stores that were asked for this page and did not
    /// answer (out of time, or failing), so their titles may be missing. The
    /// pages after it do not ask them again; a new search does. Omitted when
    /// every store answered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(example = json!(["graphicaudio"]))]
    pub unanswered: Vec<String>,
}

/// Include / exclude filters applied after identity merge.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CatalogSearchFilters {
    /// Comma-separated author names when the storefront provides them.
    #[serde(default)]
    pub authors: Vec<String>,
    /// Comma-separated narrator names when known.
    #[serde(default)]
    pub narrators: Vec<String>,
    /// Series name when the title belongs to a named series.
    #[serde(default)]
    pub series: Vec<String>,
    /// Genre labels from the catalog (comma-separated when multiple).
    #[serde(default)]
    pub genres: Vec<String>,
    /// Deduped storefront ids that contributed editions to this hit.
    #[serde(default)]
    pub sources: Vec<String>,
    /// Store ids to drop (any edition matching). Empty = no exclude.
    #[serde(default)]
    pub exclude_sources: Vec<String>,
    /// Normalized language codes (`en`, `zh`, …). When non-empty, only matching
    /// (or unknown/missing) languages pass.
    #[serde(default)]
    pub languages: Vec<String>,
    /// Substring match on narrator strings (case-insensitive), e.g. `Virtual Voice`.
    #[serde(default)]
    pub exclude_narrators: Vec<String>,
    /// Keep hits with `rating_overall >= min` or missing rating.
    #[serde(default)]
    pub min_rating: Option<f64>,
    /// Inclusive lower bound on `length_minutes`; missing length passes.
    #[serde(default)]
    pub min_length_minutes: Option<i64>,
    /// Inclusive upper bound on `length_minutes`; missing length passes.
    #[serde(default)]
    pub max_length_minutes: Option<i64>,
}

impl CatalogSearchFilters {
    /// Returns true when no include/exclude filters are set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.authors.is_empty()
            && self.narrators.is_empty()
            && self.series.is_empty()
            && self.genres.is_empty()
            && self.sources.is_empty()
            && self.exclude_sources.is_empty()
            && self.languages.is_empty()
            && self.exclude_narrators.is_empty()
            && self.min_rating.is_none()
            && self.min_length_minutes.is_none()
            && self.max_length_minutes.is_none()
    }
}

/// Options for [`catalog_search_page`].
#[derive(Debug, Clone)]
pub struct CatalogSearchPageOpts<'a> {
    /// Free-text search string entered by the operator or SPA.
    pub query: &'a str,
    /// Marketplace / region code (`us`, `uk`, …) for catalog lookups.
    pub region: &'a str,
    /// Maximum number of items returned in this page.
    pub page_size: usize,
    /// Opaque pagination token from a previous page response.
    pub cursor: Option<&'a str>,
    /// Sort field applied to the merged result set.
    pub sort: CatalogSearchSort,
    /// Ascending or descending order for [`Self::sort`].
    pub sort_dir: CatalogSortDir,
    /// Optional catalog field scope (`title`, `author`, …) when searching one facet.
    pub field: Option<CatalogSearchField>,
    /// BCP-47 / storefront language code (`en`, `de`, …) when known.
    pub language: Option<&'a str>,
    /// When true, do not default hard language filter from [`Self::language`].
    pub all_languages: bool,
    /// Server-side include/exclude filters applied after identity merge.
    pub filters: CatalogSearchFilters,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
/// Server-side pagination state keyed by an opaque `s1:<uuid>` token.
struct SearchCursorV1 {
    /// Cursor schema version; bump when the fingerprint or pending shape changes.
    v: u8,
    /// Hex fingerprint of query + sort + filters; mismatched tokens start a new search.
    fp: String,
    /// Next 1-based page to fetch per source id.
    pages: HashMap<String, u32>,
    /// Storefront ids that returned an empty page and should not be fetched again.
    exhausted: HashSet<String>,
    /// Ranked leftovers from a prior merge that have not been returned yet.
    /// Load-more drains this before advancing storefront pages so over-fetched
    /// rows below the previous page cut are not dropped.
    #[serde(default)]
    pending: Vec<PendingSearchRow>,
}

impl SearchCursorV1 {
    /// The first page of the search with fingerprint `fp`.
    fn beginning(fp: String) -> Self {
        Self {
            v: 1,
            fp,
            pages: HashMap::new(),
            exhausted: HashSet::new(),
            pending: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
/// Ranked leftover candidate held between "load more" requests.
struct PendingSearchRow {
    /// Identity-merge key (`isbn:…`, `asin:…`, or soft title+author) for this leftover.
    work_key: String,
    /// Merged storefront candidate not yet returned on a previous page.
    candidate: StorefrontCandidate,
}

/// Search every configured storefront catalog and merge by work identity.
///
/// # Arguments
///
/// * `registry` - Configured content-source or integration registry.
/// * `query` - Query vector or free-text search string.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `limit` - Maximum number of results to return.
///
/// # Returns
///
/// On success, the inner `Vec<CatalogSearchHit>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn catalog_search(
    registry: &SourceRegistry,
    query: &str,
    region: &str,
    limit: usize,
) -> Result<Vec<CatalogSearchHit>> {
    catalog_search_with_field(registry, query, region, limit, None, None).await
}

/// Like [`catalog_search`], optionally scoping storefront queries to a facet
/// (author / narrator / series / genre). When `language` is set it is applied
/// as a hard include filter (unknown/missing language still passes).
///
/// # Arguments
///
/// * `registry` - Configured content-source or integration registry.
/// * `query` - Query vector or free-text search string.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
/// * `limit` - Maximum number of results to return.
/// * `field` - Optional catalog search field scope.
/// * `language` - Optional preferred language code.
///
/// # Returns
///
/// On success, the inner `Vec<CatalogSearchHit>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn catalog_search_with_field(
    registry: &SourceRegistry,
    query: &str,
    region: &str,
    limit: usize,
    field: Option<CatalogSearchField>,
    language: Option<&str>,
) -> Result<Vec<CatalogSearchHit>> {
    let mut filters = CatalogSearchFilters::default();
    if let Some(code) = language.and_then(bookclerk_source::normalize_language) {
        filters.languages = vec![code];
    }
    let page = catalog_search_page(
        registry,
        None,
        CatalogSearchPageOpts {
            query,
            region,
            page_size: limit,
            cursor: None,
            sort: CatalogSearchSort::Relevance,
            sort_dir: CatalogSortDir::Desc,
            field,
            language,
            all_languages: false,
            filters,
        },
    )
    .await?;
    Ok(page.items)
}

/// Where a page of a catalog search starts: at the beginning, or after the
/// page whose cursor named it.
#[derive(Debug)]
pub struct CatalogSearchStart(SearchCursorV1);

/// Looks up where a search goes on, for [`catalog_search_page_from`].
///
/// [`catalog_search_page`] starts over for a cursor it does not know, which
/// suits a page a person scrolls; a caller that walks pages asks first. The
/// answer holds the position itself, so a cursor that expires meanwhile
/// changes nothing.
///
/// # Arguments
///
/// * `opts` - The search, as [`catalog_search_page_from`] will be given it.
///
/// # Returns
///
/// The beginning without a cursor, and `None` for a cursor that was not
/// handed out for this same search or has expired.
#[must_use]
pub fn catalog_search_start(opts: &CatalogSearchPageOpts<'_>) -> Option<CatalogSearchStart> {
    let fp = search_identity(opts).2;
    let Some(raw) = opts.cursor else {
        return Some(CatalogSearchStart(SearchCursorV1::beginning(fp)));
    };
    decode_cursor(raw)
        .filter(|c| raw.starts_with(CURSOR_TOKEN_PREFIX) && c.v == 1 && c.fp == fp)
        .map(CatalogSearchStart)
}

/// What makes a search this search and no other.
///
/// # Returns
///
/// The preferred language, the filters with their languages normalized, and
/// the fingerprint a cursor of the search carries.
fn search_identity(opts: &CatalogSearchPageOpts<'_>) -> (String, CatalogSearchFilters, String) {
    let preferred = opts
        .language
        .and_then(bookclerk_source::normalize_language)
        .unwrap_or_else(|| bookclerk_source::default_preferred_language().to_string());

    // Default hard language include from `lang` when the client did not pass
    // explicit `language=` filters (Discover UI always sends browser lang).
    let mut filters = opts.filters.clone();
    if !filters.languages.is_empty() {
        filters.languages = filters
            .languages
            .iter()
            .filter_map(|s| bookclerk_source::normalize_language(s))
            .collect();
        filters.languages.sort();
        filters.languages.dedup();
    } else if !opts.all_languages {
        if let Some(code) = opts.language.and_then(bookclerk_source::normalize_language) {
            filters.languages.push(code);
        }
    }

    let fp = cursor_fingerprint(
        opts.query.trim(),
        opts.sort.as_wire(),
        opts.sort_dir.as_wire(),
        opts.field.map(|f| f.as_wire()),
        Some(preferred.as_str()),
        &filters,
    );
    (preferred, filters, fp)
}

/// Paged multi-store catalog browse (filters + sort + cursor).
///
/// # Arguments
///
/// * `registry` - Configured content-source or integration registry.
/// * `pool` - The library whose shared listing pool names the recording
///   each hit is, so one recording sold by several stores is one row; `None`
///   merges hits only by shared ISBN, ASIN or store product.
/// * `opts` - Options struct for this operation.
///
/// # Returns
///
/// On success, the inner `CatalogSearchPage` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn catalog_search_page(
    registry: &SourceRegistry,
    pool: Option<&bookclerk_library::LibraryStore>,
    opts: CatalogSearchPageOpts<'_>,
) -> Result<CatalogSearchPage> {
    let fp = search_identity(&opts).2;
    let start = opts
        .cursor
        .and_then(decode_cursor)
        .filter(|c| c.v == 1 && c.fp == fp)
        .unwrap_or_else(|| SearchCursorV1::beginning(fp));
    catalog_search_page_from(registry, pool, opts, CatalogSearchStart(start)).await
}

/// [`catalog_search_page`] from a known position.
///
/// # Arguments
///
/// * `registry` - As [`catalog_search_page`].
/// * `pool` - As [`catalog_search_page`].
/// * `opts` - The search; its cursor is not read again.
/// * `start` - From [`catalog_search_start`], for the same search.
///
/// # Errors
///
/// As [`catalog_search_page`].
pub async fn catalog_search_page_from(
    registry: &SourceRegistry,
    pool: Option<&bookclerk_library::LibraryStore>,
    opts: CatalogSearchPageOpts<'_>,
    start: CatalogSearchStart,
) -> Result<CatalogSearchPage> {
    let q = opts.query.trim();
    // API defaults to 24 (12–48); typeahead may pass a smaller limit (e.g. 10).
    let page_size = opts.page_size.clamp(1, 48);
    let sort_wire = opts.sort.as_wire().to_string();
    let sort_dir_wire = opts.sort_dir.as_wire().to_string();
    if q.is_empty() || page_size == 0 {
        return Ok(CatalogSearchPage {
            items: Vec::new(),
            page_size,
            has_more: false,
            next_cursor: None,
            sort: sort_wire,
            sort_dir: sort_dir_wire,
            unanswered: Vec::new(),
        });
    }

    let region = opts.region.trim().to_ascii_lowercase();
    let region = if region.is_empty() {
        String::from("us")
    } else {
        region
    };
    let (preferred, filters, _) = search_identity(&opts);
    let CatalogSearchStart(mut cursor) = start;

    // A store the filters leave out would only cost the search time: none of
    // its titles could be shown.
    let source_ids: Vec<String> = registry
        .all()
        .iter()
        .map(|s| s.id().to_string())
        .filter(|id| store_passes_filters(id, &filters))
        .collect();
    for id in &source_ids {
        cursor.pages.entry(id.clone()).or_insert(1);
    }

    // Over-fetch a bit so exclude filters (Virtual Voice) don't starve the page.
    let per_store = (page_size.saturating_add(8)).clamp(12, 50);
    let mut by_key: HashMap<String, StorefrontCandidate> = HashMap::new();
    // Resume with ranked leftovers so prior over-fetch is not discarded.
    for row in cursor.pending.drain(..) {
        by_key.insert(row.work_key, row.candidate);
    }
    let mut any_source_has_more = false;
    let mut unanswered: BTreeSet<String> = BTreeSet::new();
    let fetch_deadline = Instant::now() + SEARCH_FETCH_BUDGET;

    // Drain pending first; only hit storefronts when the buffer cannot fill a page.
    let need_fetch = by_key
        .values()
        .filter(|c| passes_filters(c, &filters))
        .count()
        < page_size;

    if need_fetch {
        for _iter in 0..MAX_OVERFETCH_ITERS {
            let active: Vec<(String, u32)> = source_ids
                .iter()
                .filter(|id| !cursor.exhausted.contains(id.as_str()))
                .map(|id| {
                    let page = *cursor.pages.get(id).unwrap_or(&1);
                    (id.clone(), page)
                })
                .collect();
            if active.is_empty() {
                break;
            }

            let mut set = JoinSet::new();
            for (id, page) in &active {
                let Some(source) = registry.get(id) else {
                    cursor.exhausted.insert(id.clone());
                    continue;
                };
                let search_opts = CatalogSearchOpts {
                    query: q.to_string(),
                    region: region.clone(),
                    limit: per_store,
                    page: (*page).max(1),
                    sort: opts.sort,
                    field: opts.field,
                    language: Some(preferred.clone()),
                };
                let id = id.clone();
                set.spawn_traced(async move {
                    let deadline = fetch_deadline.min(Instant::now() + PER_SOURCE_SEARCH_TIMEOUT);
                    let outcome = timeout_at(deadline, source.search_catalog(&search_opts)).await;
                    (id, outcome)
                });
            }

            let mut fetched_any = false;
            // This round's hits, named with their pooled recordings before
            // they are merged into rows.
            let mut round: Vec<StorefrontCandidate> = Vec::new();
            while let Some(joined) = set.join_next().await {
                let (id, outcome) = match joined {
                    Ok(v) => v,
                    Err(err) => {
                        tracing::debug!(error = %err, "catalog search task join failed");
                        continue;
                    }
                };
                let hits = match outcome {
                    Ok(Ok(hits)) => hits,
                    Ok(Err(err)) => {
                        tracing::debug!(source = %id, error = %err, "catalog search store failed");
                        cursor.exhausted.insert(id.clone());
                        unanswered.insert(id);
                        continue;
                    }
                    Err(_) => {
                        tracing::debug!(
                            source = %id,
                            timeout_ms = PER_SOURCE_SEARCH_TIMEOUT.as_millis(),
                            "catalog search store timed out"
                        );
                        cursor.exhausted.insert(id.clone());
                        unanswered.insert(id);
                        continue;
                    }
                };
                fetched_any = true;
                let page_now = *cursor.pages.get(&id).unwrap_or(&1);
                let n = hits.len();
                if n == 0 || n < per_store {
                    cursor.exhausted.insert(id.clone());
                } else {
                    cursor.pages.insert(id.clone(), page_now.saturating_add(1));
                    any_source_has_more = true;
                }
                for hit in hits {
                    let hit = hit.decode_html_entities();
                    // The store's declared rank; 0 is "unranked" on the wire.
                    let store_rank = hit.rank_hint.filter(|rank| *rank > 0);
                    let is_dramatised = crate::candidates::is_dramatisation(
                        bookclerk_source::listing::expression_kind(hit.expression_kind),
                        &hit.title,
                        hit.subtitle.as_deref(),
                        hit.narrators().as_deref(),
                    );
                    round.push(StorefrontCandidate {
                        source: id.clone(),
                        product_id: hit.product_id.clone(),
                        title: hit.title.clone(),
                        authors: hit.authors(),
                        narrators: hit.narrators(),
                        series: hit.series(),
                        series_index: hit.series_index(),
                        asin: hit.asin_in(&region),
                        isbn: hit.isbn(),
                        cover_url: hit.cover_url.clone(),
                        seed_categories: None,
                        origin: String::from("catalog search"),
                        seed_title: None,
                        starter_genre: None,
                        store_editions: Vec::new(),
                        subtitle: hit.subtitle.clone(),
                        description: hit.description.clone(),
                        publisher: hit.publisher.clone(),
                        length_minutes: hit.length_minutes,
                        published_at: hit.published_at.clone(),
                        categories: hit.categories.clone(),
                        language: hit.language.clone(),
                        price_cents: hit.price_cents,
                        currency: hit.currency.clone(),
                        price_label: hit.price_label.clone(),
                        rating_overall: hit.rating_overall,
                        rating_count: hit.rating_count,
                        is_abridged: hit.is_abridged,
                        is_dramatised,
                        is_explicit: hit.is_explicit,
                        store_rank,
                        work_id: None,
                        expression_id: None,
                        publisher_votes: Vec::new(),
                        genre_texts: Vec::new(),
                        store_url: None,
                    });
                }
            }
            if let Some(pool) = pool {
                attach_pooled_recordings(pool, registry, &region, &mut round).await;
            }
            for hit in round {
                upsert_hit(&mut by_key, hit);
            }

            if !fetched_any || Instant::now() >= fetch_deadline {
                break;
            }

            let filtered_count = by_key
                .values()
                .filter(|c| passes_filters(c, &filters))
                .count();
            if filtered_count >= page_size {
                break;
            }
            // Continue over-fetch only while some source still has more pages.
            let still = source_ids
                .iter()
                .any(|id| !cursor.exhausted.contains(id.as_str()));
            if !still {
                break;
            }
        }
    } // need_fetch

    let mut ranked: Vec<(String, StorefrontCandidate)> = by_key
        .into_iter()
        .filter(|(_, c)| passes_filters(c, &filters))
        .collect();
    rank_candidates(&mut ranked, opts.sort, opts.sort_dir, q, &preferred);
    let page: Vec<(String, StorefrontCandidate)> =
        ranked.drain(..ranked.len().min(page_size)).collect();
    cursor.pending = ranked
        .into_iter()
        .map(|(work_key, candidate)| PendingSearchRow {
            work_key,
            candidate,
        })
        .collect();
    let sources_remain = any_source_has_more
        || source_ids
            .iter()
            .any(|id| !cursor.exhausted.contains(id.as_str()));
    let has_more = !cursor.pending.is_empty() || sources_remain;
    let mut ranked = page;
    enrich_ranked_page(registry, &mut ranked).await;
    let out: Vec<CatalogSearchHit> = ranked
        .into_iter()
        .map(|(work_key, c)| candidate_to_hit(work_key, c, &region))
        .collect();

    let next_cursor = if has_more {
        Some(encode_cursor(&cursor))
    } else {
        None
    };

    Ok(CatalogSearchPage {
        items: out,
        page_size,
        has_more,
        next_cursor,
        sort: sort_wire,
        sort_dir: sort_dir_wire,
        unanswered: unanswered.into_iter().collect(),
    })
}

/// How an enrichment store is asked for a lean search row's full record.
#[derive(Debug, Clone, PartialEq, Eq)]
enum EnrichKey {
    /// The row's ISBN, through `catalog_detail_by_isbn`.
    Isbn(String),
    /// The enrichment store's own product id for this row (it listed the
    /// work itself), through `catalog_detail`.
    Product(String),
}

/// Which catalog-detail lookups an enrichment store declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DetailLookups {
    /// `CatalogCapabilities.detailByIsbn`: any audiobook ISBN resolves.
    by_isbn: bool,
    /// `CatalogCapabilities.detailByProductId`: the store's own product ids
    /// resolve.
    by_product_id: bool,
}

impl DetailLookups {
    /// The lookups `source` declared in `describe()`.
    fn of(source: &dyn ContentSource) -> Self {
        Self {
            by_isbn: source.answers_catalog_detail_by_isbn(),
            by_product_id: source.answers_catalog_detail_by_product_id(),
        }
    }

    /// True when the store answers some detail lookup.
    fn any(self) -> bool {
        self.by_isbn || self.by_product_id
    }
}

/// Key to ask `provider` for `c`'s full record: the row's ISBN when it has
/// one and `provider` resolves ISBNs, else the product id `provider` itself
/// gave the row.
///
/// # Arguments
///
/// * `c` - The ranked search row.
/// * `provider` - Plugin id of the enrichment store.
/// * `lookups` - The detail lookups that store declared. Its own product
///   ids are sent only when it declared `detailByProductId`.
///
/// # Returns
///
/// `None` when the store has no lookup for the row: no ISBN it can resolve
/// and no edition of its own that it answers by product id.
fn enrich_key_for(
    c: &StorefrontCandidate,
    provider: &str,
    lookups: DetailLookups,
) -> Option<EnrichKey> {
    if lookups.by_isbn {
        if let Some(isbn) = c.isbn.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(EnrichKey::Isbn(isbn.to_string()));
        }
    }
    if !lookups.by_product_id {
        return None;
    }
    let own = std::iter::once((c.source.as_str(), c.product_id.as_str())).chain(
        c.store_editions
            .iter()
            .map(|ed| (ed.source.as_str(), ed.product_id.as_str())),
    );
    own.filter(|(source, _)| source.eq_ignore_ascii_case(provider))
        .map(|(_, pid)| pid.trim())
        .find(|pid| !pid.is_empty())
        .map(|pid| EnrichKey::Product(pid.to_string()))
}

/// True when description, narrators, runtime, genres, or abridged are still missing.
fn candidate_is_lean(c: &StorefrontCandidate) -> bool {
    c.description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_none()
        || c.narrators
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
        || c.length_minutes.is_none()
        || c.categories
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
        || c.is_abridged.is_none()
}

/// Asks one enrichment store for a row's full record, soft-failing to `None`.
async fn enrich_lookup(provider: &Arc<dyn ContentSource>, key: &EnrichKey) -> Option<CatalogHit> {
    let result = match key {
        EnrichKey::Isbn(isbn) => provider.catalog_detail_by_isbn(isbn).await,
        EnrichKey::Product(pid) => provider.catalog_detail(pid).await,
    };
    match result {
        Ok(hit) => hit,
        Err(err) => {
            tracing::debug!(
                source = %provider.id(),
                key = ?key,
                error = %err,
                "catalog search page enrich failed"
            );
            None
        }
    }
}

/// Fill bibliographic gaps on the final page from the stores that declared
/// `CatalogCapabilities.detailByIsbn` or `detailByProductId`.
///
/// Each lean row asks those stores in registry order (`sort_key`) and takes
/// the first full record: ISBN stores by the row's ISBN, and product stores
/// by the product id they gave the row themselves. Bounded by [`PAGE_ENRICH_TIMEOUT`] so a slow guest
/// cannot exceed the daemon search budget. Rows with no ISBN and no edition
/// at an enrichment store are skipped (title-meta / purchase-hints still fill
/// those in the detail modal).
async fn enrich_ranked_page(
    registry: &SourceRegistry,
    ranked: &mut [(String, StorefrontCandidate)],
) {
    let providers: Vec<Arc<dyn ContentSource>> = registry
        .routed()
        .into_iter()
        .filter(|source| DetailLookups::of(source.as_ref()).any())
        .collect();
    enrich_page_from(&providers, ranked).await;
}

/// [`enrich_ranked_page`] over an explicit provider list (for tests).
async fn enrich_page_from(
    providers: &[Arc<dyn ContentSource>],
    ranked: &mut [(String, StorefrontCandidate)],
) {
    if providers.is_empty() {
        return;
    }
    let pending: Vec<(usize, Vec<(usize, EnrichKey)>)> = ranked
        .iter()
        .enumerate()
        .filter(|(_, (_, c))| candidate_is_lean(c))
        .filter_map(|(i, (_, c))| {
            let keys: Vec<(usize, EnrichKey)> = providers
                .iter()
                .enumerate()
                .filter_map(|(p, provider)| {
                    let lookups = DetailLookups::of(provider.as_ref());
                    enrich_key_for(c, provider.id(), lookups).map(|k| (p, k))
                })
                .collect();
            (!keys.is_empty()).then_some((i, keys))
        })
        .collect();
    if pending.is_empty() {
        return;
    }

    let enrich = async {
        for chunk in pending.chunks(PAGE_ENRICH_CONCURRENCY) {
            let mut set = JoinSet::new();
            for (i, keys) in chunk {
                let i = *i;
                let keys: Vec<(Arc<dyn ContentSource>, EnrichKey)> = keys
                    .iter()
                    .filter_map(|(p, key)| providers.get(*p).map(|src| (src.clone(), key.clone())))
                    .collect();
                set.spawn_traced(async move {
                    for (provider, key) in &keys {
                        if let Some(hit) = enrich_lookup(provider, key).await {
                            return (i, Some((provider.id().to_string(), hit)));
                        }
                    }
                    (i, None)
                });
            }
            while let Some(joined) = set.join_next().await {
                if let Ok((i, Some((provider, hit)))) = joined {
                    if let Some((_, c)) = ranked.get_mut(i) {
                        apply_catalog_detail_hit(c, &provider, hit);
                    }
                }
            }
        }
    };

    if timeout(PAGE_ENRICH_TIMEOUT, enrich).await.is_err() {
        tracing::debug!(
            pending = pending.len(),
            timeout_ms = PAGE_ENRICH_TIMEOUT.as_millis(),
            "catalog search page enrich timed out"
        );
    }
}

/// Merges an enrichment store's catalog-detail record onto a ranked search
/// candidate: it fills missing fields and adds that store's edition, since
/// the store just confirmed it lists the work.
fn apply_catalog_detail_hit(c: &mut StorefrontCandidate, provider: &str, hit: CatalogHit) {
    let from = hit_to_candidate(provider, hit);
    merge_candidate_metadata(c, &from);
}

/// Builds a public search hit, including Audible-only purchase-hint seeds when trusted.
fn candidate_to_hit(work_key: String, c: StorefrontCandidate, region: &str) -> CatalogSearchHit {
    let mut sources: Vec<String> = c.store_editions.iter().map(|e| e.source.clone()).collect();
    sources.sort();
    sources.dedup();
    let mut purchase_hints = Vec::new();
    // Align with resolve_purchase_hints: Audible-only URL seeds on cards.
    if crate::purchase::seed_source_is_trusted(&c.source) {
        if let Some(label) = c.price_label.clone().filter(|s| !s.is_empty()) {
            if let Some(hint) = crate::purchase::seed_purchase_hint(
                &c.source,
                &c.product_id,
                Some(c.title.clone()),
                region,
            ) {
                purchase_hints.push(crate::purchase::PurchaseHint {
                    price_cents: c.price_cents,
                    currency: c.currency.clone(),
                    price_label: Some(label),
                    ..hint
                });
            }
        }
    }
    CatalogSearchHit {
        cover_path: None,
        taste_match: None,
        work_key,
        title: c.title,
        authors: c.authors,
        narrators: c.narrators,
        series: c.series,
        series_index: c.series_index,
        asin: c.asin,
        isbn: c.isbn,
        cover_url: c.cover_url,
        store_editions: c.store_editions,
        sources,
        subtitle: c.subtitle,
        description: c.description,
        publisher: c.publisher,
        length_minutes: c.length_minutes,
        published_at: c.published_at,
        genres: c.categories,
        language: c.language,
        is_abridged: c.is_abridged,
        is_explicit: c.is_explicit,
        rating_overall: c.rating_overall,
        rating_count: c.rating_count,
        price_cents: c.price_cents,
        purchase_hints,
        available_through: Vec::new(),
        in_library: None,
        library_work_id: None,
        library_languages: Vec::new(),
    }
}

/// Prior mean for Bayesian rating sort (typical audiobook catalog average).
const RATING_SORT_PRIOR_MEAN: f64 = 4.0;
/// Virtual rating count — raw averages need this many votes to dominate.
const RATING_SORT_PRIOR_STRENGTH: f64 = 100.0;

/// Deterministic Bayesian average: `(v/(v+m))*R + (m/(v+m))*C`.
///
/// Missing counts use `v = 0` so a 5.0 with few/no votes cannot outrank a
/// slightly lower score with a large sample.
#[must_use]
fn bayesian_rating_score(rating: f64, count: Option<i64>) -> f64 {
    let v = count.unwrap_or(0).max(0) as f64;
    let m = RATING_SORT_PRIOR_STRENGTH;
    let c = RATING_SORT_PRIOR_MEAN;
    (v / (v + m)) * rating + (m / (v + m)) * c
}

/// Reverses an ordering when the requested sort direction is descending.
fn apply_sort_dir(ord: Ordering, dir: CatalogSortDir) -> Ordering {
    match dir {
        CatalogSortDir::Asc => ord,
        CatalogSortDir::Desc => ord.reverse(),
    }
}

/// Compare optional numeric keys; missing values always sort last.
fn cmp_opt_i64(a: Option<i64>, b: Option<i64>, dir: CatalogSortDir) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(av), Some(bv)) => apply_sort_dir(av.cmp(&bv), dir),
    }
}

/// Compares optional floats; missing values always sort last regardless of direction.
fn cmp_opt_f64(a: Option<f64>, b: Option<f64>, dir: CatalogSortDir) -> Ordering {
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(av), Some(bv)) => apply_sort_dir(av.partial_cmp(&bv).unwrap_or(Ordering::Equal), dir),
    }
}

/// Sorts merged candidates by the requested field, then store-count, language, and title.
fn rank_candidates(
    out: &mut [(String, StorefrontCandidate)],
    sort: CatalogSearchSort,
    dir: CatalogSortDir,
    q: &str,
    preferred: &str,
) {
    let q_lower = q.to_ascii_lowercase();
    // Relevance keeps Audible/page order regardless of sort_dir (dir is stored
    // for prefs when the user switches to a directional sort).
    let effective_dir = if matches!(sort, CatalogSearchSort::Relevance) {
        CatalogSortDir::Asc
    } else {
        dir
    };
    out.sort_by(|(_, a), (_, b)| {
        let primary = match sort {
            CatalogSearchSort::Title => apply_sort_dir(
                a.title
                    .to_ascii_lowercase()
                    .cmp(&b.title.to_ascii_lowercase()),
                effective_dir,
            ),
            CatalogSearchSort::Author => apply_sort_dir(
                a.authors
                    .as_deref()
                    .unwrap_or("")
                    .to_ascii_lowercase()
                    .cmp(&b.authors.as_deref().unwrap_or("").to_ascii_lowercase()),
                effective_dir,
            ),
            CatalogSearchSort::Price => cmp_opt_i64(a.price_cents, b.price_cents, effective_dir),
            CatalogSearchSort::Length => {
                cmp_opt_i64(a.length_minutes, b.length_minutes, effective_dir)
            }
            CatalogSearchSort::Rating => {
                let a_score = a
                    .rating_overall
                    .map(|r| bayesian_rating_score(r, a.rating_count));
                let b_score = b
                    .rating_overall
                    .map(|r| bayesian_rating_score(r, b.rating_count));
                cmp_opt_f64(a_score, b_score, effective_dir)
            }
            CatalogSearchSort::Relevance => {
                let a_rank = a.store_rank.unwrap_or(u32::MAX);
                let b_rank = b.store_rank.unwrap_or(u32::MAX);
                // Storefront rank order: rank 1 first (ignore sort_dir).
                a_rank.cmp(&b_rank)
            }
            CatalogSearchSort::Popularity => {
                let a_rank = a.store_rank.unwrap_or(u32::MAX);
                let b_rank = b.store_rank.unwrap_or(u32::MAX);
                // store_rank 1 = most popular. Invert so Asc = least popular
                // first and Desc = most popular first (matches rating/price).
                apply_sort_dir(b_rank.cmp(&a_rank), effective_dir)
            }
        };
        primary
            .then_with(|| {
                if matches!(
                    sort,
                    CatalogSearchSort::Popularity | CatalogSearchSort::Relevance
                ) {
                    Ordering::Equal
                } else if matches!(sort, CatalogSearchSort::Rating) {
                    let a_rank = a.store_rank.unwrap_or(u32::MAX);
                    let b_rank = b.store_rank.unwrap_or(u32::MAX);
                    a_rank.cmp(&b_rank)
                } else {
                    Ordering::Equal
                }
            })
            .then_with(|| b.store_editions.len().cmp(&a.store_editions.len()))
            .then_with(|| {
                bookclerk_source::language_rank(a.language.as_deref(), preferred).cmp(
                    &bookclerk_source::language_rank(b.language.as_deref(), preferred),
                )
            })
            .then_with(|| {
                let a_match = a.title.to_ascii_lowercase().starts_with(&q_lower) as u8;
                let b_match = b.title.to_ascii_lowercase().starts_with(&q_lower) as u8;
                b_match.cmp(&a_match)
            })
            .then_with(|| a.title.len().cmp(&b.title.len()))
            .then_with(|| a.title.cmp(&b.title))
            .then_with(|| a.product_id.cmp(&b.product_id))
    });
}

/// True when a candidate survives include/exclude filters after identity merge.
fn passes_filters(c: &StorefrontCandidate, f: &CatalogSearchFilters) -> bool {
    if f.is_empty() {
        return true;
    }
    if !f.exclude_narrators.is_empty() {
        let narr = c.narrators.as_deref().unwrap_or("").to_ascii_lowercase();
        for ex in &f.exclude_narrators {
            let needle = ex.trim().to_ascii_lowercase();
            if !needle.is_empty() && narr.contains(&needle) {
                return false;
            }
        }
    }
    if !f.languages.is_empty() && !language_passes(c.language.as_deref(), &f.languages) {
        return false;
    }
    if let Some(min) = f.min_rating {
        if let Some(r) = c.rating_overall {
            if r < min {
                return false;
            }
        }
    }
    if let Some(min_len) = f.min_length_minutes {
        if let Some(len) = c.length_minutes {
            if len < min_len {
                return false;
            }
        }
    }
    if let Some(max_len) = f.max_length_minutes {
        if let Some(len) = c.length_minutes {
            if len > max_len {
                return false;
            }
        }
    }
    if !f.authors.is_empty() && !list_matches_any(c.authors.as_deref(), &f.authors) {
        return false;
    }
    if !f.narrators.is_empty() && !list_matches_any(c.narrators.as_deref(), &f.narrators) {
        return false;
    }
    if !f.series.is_empty() {
        // Series compare by key, so a filter for `King and Maxwell` keeps
        // a store's `King & Maxwell` too.
        let series = bookclerk_resolve::series_key(c.series.as_deref().unwrap_or(""));
        let ok = f.series.iter().any(|want| {
            let w = bookclerk_resolve::series_key(want);
            !w.is_empty() && series == w
        });
        if !ok {
            return false;
        }
    }
    if !f.genres.is_empty() && !genres_match_any(c.categories.as_deref(), &f.genres) {
        return false;
    }
    let hit_sources: HashSet<String> = c
        .store_editions
        .iter()
        .map(|e| e.source.to_ascii_lowercase())
        .chain(std::iter::once(c.source.to_ascii_lowercase()))
        .collect();
    if !f.exclude_sources.is_empty() {
        let excluded: HashSet<String> = f
            .exclude_sources
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect();
        // Drop when every edition is on an excluded store (multi-store works
        // still pass if any included store remains).
        if !hit_sources.is_empty() && hit_sources.iter().all(|s| excluded.contains(s)) {
            return false;
        }
    }
    if !f.sources.is_empty() {
        let ok = f.sources.iter().any(|want| {
            let w = want.trim().to_ascii_lowercase();
            !w.is_empty() && hit_sources.contains(&w)
        });
        if !ok {
            return false;
        }
    }
    true
}

/// Whether a hit only the store `id` sells can pass the store filters, so
/// the store is worth asking.
///
/// # Arguments
///
/// * `id` - The store's id.
/// * `f` - The search's filters.
fn store_passes_filters(id: &str, f: &CatalogSearchFilters) -> bool {
    let names = |list: &[String]| list.iter().any(|s| s.trim().eq_ignore_ascii_case(id));
    (f.sources.iter().all(|s| s.trim().is_empty()) || names(&f.sources))
        && !names(&f.exclude_sources)
}

/// Hard language include: known other languages fail; unknown/missing passes
/// (GraphicAudio and other sparse sources may still omit language).
fn language_passes(hit_language: Option<&str>, allowed: &[String]) -> bool {
    let allowed: HashSet<String> = allowed
        .iter()
        .filter_map(|s| bookclerk_source::normalize_language(s))
        .collect();
    if allowed.is_empty() {
        return true;
    }
    match hit_language.and_then(bookclerk_source::normalize_language) {
        None => true,
        Some(code) => allowed.contains(&code),
    }
}

/// True when any comma/semicolon-separated haystack token equals or contains a needle.
fn list_matches_any(hay: Option<&str>, needles: &[String]) -> bool {
    tokens_match_any(hay.unwrap_or("").split([',', ';', '&', '/']), needles)
}

/// True when any of a hit's genre labels ([`bookclerk_library::genre_labels`])
/// equals or contains a needle. A label such as "Mystery, Thriller &
/// Suspense" stays whole, so its comma does not split it.
fn genres_match_any(hay: Option<&str>, needles: &[String]) -> bool {
    tokens_match_any(bookclerk_library::genre_labels(hay.unwrap_or("")), needles)
}

/// True when any haystack token, trimmed and compared case-insensitively,
/// equals or contains a needle.
///
/// # Arguments
///
/// * `tokens` - The haystack, already split.
/// * `needles` - What the filter asks for.
fn tokens_match_any<'a>(tokens: impl Iterator<Item = &'a str>, needles: &[String]) -> bool {
    let parts: Vec<String> = tokens
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase())
        .collect();
    if parts.is_empty() {
        return false;
    }
    needles.iter().any(|n| {
        let n = n.trim().to_ascii_lowercase();
        !n.is_empty() && parts.iter().any(|p| p == &n || p.contains(&n))
    })
}

/// Hex-encoded fingerprint of query, sort, and filters so a reused cursor cannot mix searches.
fn cursor_fingerprint(
    q: &str,
    sort: &str,
    sort_dir: &str,
    field: Option<&str>,
    lang: Option<&str>,
    filters: &CatalogSearchFilters,
) -> String {
    let payload = serde_json::json!({
        "q": q,
        "sort": sort,
        "sort_dir": sort_dir,
        "field": field,
        "lang": lang,
        "authors": sorted_norm(&filters.authors),
        "narrators": sorted_norm(&filters.narrators),
        "series": sorted_norm(&filters.series),
        "genres": sorted_norm(&filters.genres),
        "sources": sorted_norm(&filters.sources),
        "exclude_sources": sorted_norm(&filters.exclude_sources),
        "languages": sorted_norm(&filters.languages),
        "exclude_narrators": sorted_norm(&filters.exclude_narrators),
        "min_rating": filters.min_rating,
        "min_length_minutes": filters.min_length_minutes,
        "max_length_minutes": filters.max_length_minutes,
    });
    hex::encode(serde_json::to_vec(&payload).unwrap_or_default())
}

/// Lowercased, trimmed, sorted, deduped strings for stable cursor fingerprints.
fn sorted_norm(v: &[String]) -> Vec<String> {
    let mut out: Vec<String> = v
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Stores cursor state in the TTL cache and returns a short `s1:<uuid>` token.
fn encode_cursor(c: &SearchCursorV1) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    cursor_cache().insert(id.clone(), c.clone());
    format!("{CURSOR_TOKEN_PREFIX}{id}")
}

/// Loads a `s1:` token from the cache, or decodes a legacy hex-encoded cursor blob.
fn decode_cursor(raw: &str) -> Option<SearchCursorV1> {
    let raw = raw.trim();
    if let Some(id) = raw.strip_prefix(CURSOR_TOKEN_PREFIX) {
        return cursor_cache().get(id);
    }
    // Legacy clients may still send hex-encoded cursors from before the
    // server-side token change; accept them when they decode cleanly.
    let bytes = hex::decode(raw).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Merges a storefront hit into the row of the same recording, or adds it
/// as a row of its own.
///
/// Hits are one recording when they share an ISBN or ASIN, are the same
/// store product, or were resolved into the same expression by the shared
/// listing pool (see [`attach_pooled_recordings`]). Hits from two stores
/// that share none of those are one recording when they name the same work
/// and narrators and their runtimes match (see
/// [`crate::candidates::same_recording_by_runtime`]). Title and authors
/// alone never merge hits, so another recording of the book (a different
/// narrator, a dramatisation, an abridgement) stays a row of its own with
/// its own cover and price.
///
/// # Arguments
///
/// * `map` - Search rows by key.
/// * `hit` - The incoming hit.
fn upsert_hit(map: &mut HashMap<String, StorefrontCandidate>, mut hit: StorefrontCandidate) {
    push_edition(
        &mut hit.store_editions,
        StoreEdition::new(&hit.source, &hit.product_id),
    );
    if let Some(isbn) = hit.isbn.as_mut() {
        let n = bookclerk_enrich::canonicalize_isbn(isbn);
        if !n.is_empty() {
            *isbn = n;
        }
    }
    if let Some(mut existing) = same_recording_key(map, &hit).and_then(|key| map.remove(&key)) {
        merge_candidate_metadata(&mut existing, &hit);
        insert_search_row(map, existing);
        return;
    }
    insert_search_row(map, hit);
}

/// Stores a search row under a key that names its recording on every page.
///
/// A row with an ISBN or ASIN is keyed by it. Any other row's title and
/// authors key is qualified with its store and product, so two recordings
/// with one title keep apart keys even when they arrive on different pages
/// (the web app drops a later row whose key it already showed).
///
/// # Arguments
///
/// * `map` - Search rows by key; `row` must not be in it.
/// * `row` - The row to store.
fn insert_search_row(map: &mut HashMap<String, StorefrontCandidate>, row: StorefrontCandidate) {
    let key = crate::identity::hard_work_key(row.asin.as_deref(), row.isbn.as_deref())
        .unwrap_or_else(|| {
            format!(
                "{}|{}:{}",
                crate::identity::candidate_map_key(&row),
                row.source,
                row.product_id
            )
        });
    map.insert(key, row);
}

/// Names the recording each hit is, from the shared listing pool.
///
/// A hit whose store product the pool resolved into exactly one expression
/// gets that expression, so listings of one recording at stores that share
/// no ISBN or ASIN still become one row. A product the pool never listed, or
/// one it placed in two recordings, is left as it is.
///
/// # Arguments
///
/// * `pool` - The library holding the shared listing pool.
/// * `registry` - Maps each hit's store to the plugin key it pools under.
/// * `region` - The marketplace the stores were searched in, which scopes
///   each hit's product id.
/// * `hits` - One fetch round's hits.
async fn attach_pooled_recordings(
    pool: &bookclerk_library::LibraryStore,
    registry: &SourceRegistry,
    region: &str,
    hits: &mut [StorefrontCandidate],
) {
    let keys: Vec<Option<bookclerk_library::ListedProduct>> = hits
        .iter()
        .map(|hit| {
            let source = registry.get(&hit.source)?;
            Some(bookclerk_library::ListedProduct::new(
                source.plugin_key(),
                region,
                hit.product_id.clone(),
            ))
        })
        .collect();
    let pairs: Vec<bookclerk_library::ListedProduct> = keys.iter().flatten().cloned().collect();
    if pairs.is_empty() {
        return;
    }
    let expressions = match pool.listing_expressions(&pairs).await {
        Ok(found) => found,
        Err(err) => {
            tracing::debug!(error = %err, "catalog search could not read pooled recordings");
            return;
        }
    };
    for (hit, key) in hits.iter_mut().zip(keys) {
        let Some(found) = key.and_then(|key| expressions.get(&key)) else {
            continue;
        };
        if let [only] = found.iter().collect::<Vec<_>>().as_slice() {
            hit.expression_id = Some((*only).clone());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A genre filter matches a store category with a comma in it whole,
    /// and still finds a genre inside a combined category name.
    #[test]
    fn a_genre_filter_keeps_a_category_with_a_comma_whole() {
        let audible = Some("Mystery, Thriller & Suspense; Thriller & Suspense; Suspense");
        assert!(genres_match_any(
            audible,
            &["Mystery, Thriller & Suspense".into()]
        ));
        assert!(genres_match_any(audible, &["suspense".into()]));
        assert!(!genres_match_any(audible, &["Romance".into()]));
        assert!(genres_match_any(
            Some("Science Fiction & Fantasy"),
            &["Fantasy".into()]
        ));
        assert!(!genres_match_any(None, &["Fantasy".into()]));
    }

    fn cand(narrators: Option<&str>, authors: Option<&str>) -> StorefrontCandidate {
        StorefrontCandidate {
            source: "audible".into(),
            product_id: "B00TEST".into(),
            title: "Adventure".into(),
            authors: authors.map(str::to_string),
            narrators: narrators.map(str::to_string),
            series: None,
            series_index: None,
            asin: Some("B00TEST".into()),
            isbn: None,
            cover_url: None,
            seed_categories: None,
            origin: "test".into(),
            seed_title: None,
            starter_genre: None,
            store_editions: vec![StoreEdition::new("audible", "B00TEST")],
            subtitle: None,
            description: None,
            publisher: None,
            length_minutes: None,
            published_at: None,
            categories: Some("Fantasy; Adventure".into()),
            language: Some("english".into()),
            price_cents: None,
            currency: None,
            price_label: None,
            rating_overall: None,
            rating_count: None,
            is_abridged: None,
            is_dramatised: false,
            is_explicit: None,
            store_rank: Some(0),
            work_id: None,
            expression_id: None,
            publisher_votes: Vec::new(),
            genre_texts: Vec::new(),
            store_url: None,
        }
    }

    #[test]
    fn exclude_virtual_voice_substring() {
        let f = CatalogSearchFilters {
            exclude_narrators: vec![String::from("Virtual Voice")],
            ..Default::default()
        };
        assert!(!passes_filters(
            &cand(Some("Virtual Voice"), Some("Author")),
            &f
        ));
        assert!(passes_filters(
            &cand(Some("Ray Porter"), Some("Author")),
            &f
        ));
    }

    #[test]
    fn include_genre_and_author() {
        let f = CatalogSearchFilters {
            authors: vec![String::from("Andy Weir")],
            genres: vec![String::from("Adventure")],
            ..Default::default()
        };
        assert!(passes_filters(&cand(None, Some("Andy Weir")), &f));
        assert!(!passes_filters(&cand(None, Some("Someone Else")), &f));
    }

    #[test]
    fn language_include_drops_other_keeps_unknown() {
        let f = CatalogSearchFilters {
            languages: vec![String::from("en")],
            ..Default::default()
        };
        let mut en = cand(None, Some("Author"));
        en.language = Some("english".into());
        let mut zh = cand(None, Some("Author"));
        zh.language = Some("chinese".into());
        let mut es = cand(None, Some("Author"));
        es.language = Some("Spanish".into());
        let mut unknown = cand(None, Some("Author"));
        unknown.language = None;
        assert!(passes_filters(&en, &f));
        assert!(!passes_filters(&zh, &f));
        assert!(!passes_filters(&es, &f));
        assert!(passes_filters(&unknown, &f));
    }

    #[test]
    fn min_rating_drops_low_keeps_unknown() {
        let f = CatalogSearchFilters {
            min_rating: Some(4.0),
            ..Default::default()
        };
        let mut high = cand(None, Some("Author"));
        high.rating_overall = Some(4.5);
        let mut low = cand(None, Some("Author"));
        low.rating_overall = Some(3.2);
        let mut unknown = cand(None, Some("Author"));
        unknown.rating_overall = None;
        assert!(passes_filters(&high, &f));
        assert!(!passes_filters(&low, &f));
        assert!(passes_filters(&unknown, &f));
    }

    #[test]
    fn length_bounds_keep_unknown() {
        let f = CatalogSearchFilters {
            min_length_minutes: Some(360),
            max_length_minutes: Some(720),
            ..Default::default()
        };
        let mut ok = cand(None, Some("Author"));
        ok.length_minutes = Some(480);
        let mut short = cand(None, Some("Author"));
        short.length_minutes = Some(120);
        let mut long = cand(None, Some("Author"));
        long.length_minutes = Some(900);
        let mut unknown = cand(None, Some("Author"));
        unknown.length_minutes = None;
        assert!(passes_filters(&ok, &f));
        assert!(!passes_filters(&short, &f));
        assert!(!passes_filters(&long, &f));
        assert!(passes_filters(&unknown, &f));
    }

    #[test]
    fn exclude_sources_drops_when_all_editions_excluded() {
        let f = CatalogSearchFilters {
            exclude_sources: vec![String::from("audible")],
            ..Default::default()
        };
        assert!(!passes_filters(&cand(None, Some("Author")), &f));
        let mut multi = cand(None, Some("Author"));
        multi.store_editions = vec![
            StoreEdition::new("audible", "B00A"),
            StoreEdition::new("chirp", "chirp-1"),
        ];
        assert!(passes_filters(&multi, &f));
    }

    #[test]
    fn rank_price_missing_last_asc() {
        let mut rows = vec![
            ("a".into(), {
                let mut c = cand(None, Some("A"));
                c.product_id = "a".into();
                c.price_cents = Some(999);
                c
            }),
            ("b".into(), {
                let mut c = cand(None, Some("B"));
                c.product_id = "b".into();
                c.price_cents = None;
                c
            }),
            ("c".into(), {
                let mut c = cand(None, Some("C"));
                c.product_id = "c".into();
                c.price_cents = Some(499);
                c
            }),
        ];
        rank_candidates(
            &mut rows,
            CatalogSearchSort::Price,
            CatalogSortDir::Asc,
            "q",
            "en",
        );
        assert_eq!(rows[0].0, "c");
        assert_eq!(rows[1].0, "a");
        assert_eq!(rows[2].0, "b");
    }

    #[test]
    fn bayesian_rating_prefers_high_volume_over_tiny_perfect() {
        let tiny = bayesian_rating_score(5.0, Some(16));
        let popular = bayesian_rating_score(4.8, Some(149_000));
        assert!(
            popular > tiny,
            "expected 4.8/149k ({popular}) > 5.0/16 ({tiny})"
        );
    }

    #[test]
    fn rank_rating_desc_prefers_volume_backed_score() {
        let mut rows = vec![
            ("tiny".into(), {
                let mut c = cand(None, Some("A"));
                c.product_id = "tiny".into();
                c.title = "Tiny Perfect".into();
                c.rating_overall = Some(5.0);
                c.rating_count = Some(16);
                c
            }),
            ("popular".into(), {
                let mut c = cand(None, Some("B"));
                c.product_id = "popular".into();
                c.title = "Popular Near Perfect".into();
                c.rating_overall = Some(4.8);
                c.rating_count = Some(149_000);
                c
            }),
        ];
        rank_candidates(
            &mut rows,
            CatalogSearchSort::Rating,
            CatalogSortDir::Desc,
            "q",
            "en",
        );
        assert_eq!(rows[0].0, "popular");
        assert_eq!(rows[1].0, "tiny");
    }

    #[test]
    fn rank_popularity_asc_least_first_desc_most_first() {
        let make = |id: &str, rank: u32| -> (String, StorefrontCandidate) {
            let mut c = cand(None, Some(id));
            c.product_id = id.into();
            c.title = id.into();
            c.store_rank = Some(rank);
            (id.into(), c)
        };
        let mut asc = vec![make("top", 0), make("mid", 1), make("low", 5)];
        rank_candidates(
            &mut asc,
            CatalogSearchSort::Popularity,
            CatalogSortDir::Asc,
            "q",
            "en",
        );
        assert_eq!(
            asc.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
            vec!["low", "mid", "top"]
        );

        let mut desc = vec![make("top", 0), make("mid", 1), make("low", 5)];
        rank_candidates(
            &mut desc,
            CatalogSearchSort::Popularity,
            CatalogSortDir::Desc,
            "q",
            "en",
        );
        assert_eq!(
            desc.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
            vec!["top", "mid", "low"]
        );
    }

    #[test]
    fn cursor_roundtrip() {
        let c = SearchCursorV1 {
            v: 1,
            fp: String::from("abc"),
            pages: HashMap::from([(String::from("audible"), 2), (String::from("chirp"), 1)]),
            exhausted: HashSet::from([String::from("graphicaudio")]),
            pending: vec![PendingSearchRow {
                work_key: String::from("asin:B00TEST"),
                candidate: StorefrontCandidate {
                    source: String::from("audible"),
                    product_id: String::from("B00TEST"),
                    title: String::from("Pending Title"),
                    authors: None,
                    narrators: None,
                    series: None,
                    series_index: None,
                    asin: Some(String::from("B00TEST")),
                    isbn: None,
                    cover_url: None,
                    seed_categories: None,
                    origin: String::from("test"),
                    seed_title: None,
                    starter_genre: None,
                    store_editions: Vec::new(),
                    subtitle: None,
                    description: None,
                    publisher: None,
                    length_minutes: None,
                    published_at: None,
                    categories: None,
                    language: None,
                    price_cents: None,
                    currency: None,
                    price_label: None,
                    rating_overall: None,
                    rating_count: None,
                    is_abridged: None,
                    is_dramatised: false,
                    is_explicit: None,
                    store_rank: None,
                    work_id: None,
                    expression_id: None,
                    publisher_votes: Vec::new(),
                    genre_texts: Vec::new(),
                    store_url: None,
                },
            }],
        };
        let enc = encode_cursor(&c);
        assert!(
            enc.starts_with(CURSOR_TOKEN_PREFIX),
            "wire cursor must be a short opaque token, got len={}",
            enc.len()
        );
        assert!(
            enc.len() < 80,
            "opaque cursor must stay well under URI limits, got {}",
            enc.len()
        );
        let dec = decode_cursor(&enc).expect("decode");
        assert_eq!(dec.v, 1);
        assert_eq!(dec.fp, "abc");
        assert_eq!(dec.pages.get("audible"), Some(&2));
        assert!(dec.exhausted.contains("graphicaudio"));
        assert_eq!(dec.pending.len(), 1);
        assert_eq!(dec.pending[0].work_key, "asin:B00TEST");

        // Legacy hex cursors still decode for in-flight sessions.
        let legacy = hex::encode(serde_json::to_vec(&c).unwrap());
        let legacy_dec = decode_cursor(&legacy).expect("legacy hex");
        assert_eq!(legacy_dec.pending[0].work_key, "asin:B00TEST");
    }

    /// A store that declared `detailByIsbn` (and, when `by_product_id` is
    /// set, `detailByProductId`): answers detail lookups from `answer` and
    /// records every call.
    pub(crate) struct DetailStore {
        /// Store id.
        pub(crate) id: &'static str,
        /// True when the store declared `detailByIsbn`.
        pub(crate) by_isbn: bool,
        /// True when the store declared `detailByProductId`.
        pub(crate) by_product_id: bool,
        /// True when the store declared `detailByAsin` and
        /// `customerReviews`.
        pub(crate) by_asin: bool,
        /// Record every lookup returns; `None` answers "not found".
        pub(crate) answer: Option<CatalogHit>,
        /// When true every lookup fails, as a broken store would.
        pub(crate) fails: bool,
        /// When true a catalog search never answers.
        pub(crate) hangs: bool,
        /// Calls made, as `isbn:<v>`, `product:<v>` or `search:<page>`.
        pub(crate) calls: Arc<std::sync::Mutex<Vec<String>>>,
        /// Hits the first page of every catalog search returns.
        pub(crate) listed: Vec<CatalogHit>,
    }

    impl DetailStore {
        /// Records one lookup and returns the canned answer, or fails.
        fn record(&self, call: String) -> bookclerk_source::Result<Option<CatalogHit>> {
            self.calls.lock().unwrap().push(call);
            if self.fails {
                return Err(bookclerk_source::SourceError::api("store is down"));
            }
            Ok(self.answer.clone())
        }
    }

    #[async_trait::async_trait]
    impl ContentSource for DetailStore {
        fn id(&self) -> &str {
            self.id
        }

        fn portal_auth_mode(&self) -> bookclerk_source::PortalAuthMode {
            bookclerk_source::PortalAuthMode::Password
        }

        fn portal_brand(&self) -> bookclerk_source::SourceBrand {
            bookclerk_source::SourceBrand {
                id: "fake",
                name: "Fake",
                bg: "#000000",
                fg: "#ffffff",
                accent: "#000000",
                icon_url: "",
            }
        }

        async fn login(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::LoginOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceAccount> {
            Err(bookclerk_source::SourceError::api("unused"))
        }

        async fn list_accounts(
            &self,
            _scope: &bookclerk_library::SourceScope,
        ) -> bookclerk_source::Result<Vec<bookclerk_source::SourceAccount>> {
            Ok(Vec::new())
        }

        async fn scan(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _opts: bookclerk_source::ScanOptions,
        ) -> bookclerk_source::Result<bookclerk_source::ScanSummary> {
            Ok(bookclerk_source::ScanSummary::default())
        }

        async fn fetch_title(
            &self,
            _scope: &bookclerk_library::SourceScope,
            _account_id: &str,
            _title_id: &str,
            _opts: &bookclerk_source::FetchOptions,
        ) -> bookclerk_source::Result<bookclerk_source::SourceFetch> {
            Err(bookclerk_source::SourceError::api("unused"))
        }

        fn answers_catalog_detail_by_isbn(&self) -> bool {
            self.by_isbn
        }

        fn answers_catalog_detail_by_product_id(&self) -> bool {
            self.by_product_id
        }

        fn answers_catalog_detail_by_asin(&self) -> bool {
            self.by_asin
        }

        async fn catalog_detail_by_asin(
            &self,
            asin: &str,
            region: &str,
        ) -> bookclerk_source::Result<Option<CatalogHit>> {
            self.record(format!("asin:{region}:{asin}"))
        }

        fn answers_customer_reviews(&self) -> bool {
            self.by_asin
        }

        async fn customer_reviews(
            &self,
            query: &bookclerk_plugin_sdk::ListReviewsParams,
        ) -> bookclerk_source::Result<bookclerk_plugin_sdk::CustomerReviews> {
            let call = format!("reviews:{}:{}", query.product_id, query.page);
            let found = self.record(call)?;
            Ok(bookclerk_plugin_sdk::CustomerReviews {
                reviews: found
                    .and_then(|hit| hit.description)
                    .map(|body| bookclerk_plugin_sdk::CustomerReview {
                        body,
                        rating_overall: Some(5),
                        ..Default::default()
                    })
                    .into_iter()
                    .collect(),
                next_page: (query.page == 1).then_some(2),
            })
        }

        async fn search_catalog(
            &self,
            opts: &CatalogSearchOpts,
        ) -> bookclerk_source::Result<Vec<CatalogHit>> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("search:{}", opts.page));
            if self.hangs {
                std::future::pending::<()>().await;
            }
            if self.fails {
                return Err(bookclerk_source::SourceError::api("store is down"));
            }
            Ok(if opts.page <= 1 {
                self.listed.clone()
            } else {
                Vec::new()
            })
        }

        async fn catalog_detail(
            &self,
            product_id: &str,
        ) -> bookclerk_source::Result<Option<CatalogHit>> {
            self.record(format!("product:{product_id}"))
        }

        async fn catalog_detail_by_isbn(
            &self,
            isbn: &str,
        ) -> bookclerk_source::Result<Option<CatalogHit>> {
            self.record(format!("isbn:{isbn}"))
        }
    }

    /// A [`DetailStore`] and the log of calls made to it.
    fn detail_store(
        id: &'static str,
        answer: Option<CatalogHit>,
    ) -> (Arc<dyn ContentSource>, Arc<std::sync::Mutex<Vec<String>>>) {
        detail_store_with(id, answer, false)
    }

    /// A [`DetailStore`] that may fail every lookup, and its call log.
    fn detail_store_with(
        id: &'static str,
        answer: Option<CatalogHit>,
        fails: bool,
    ) -> (Arc<dyn ContentSource>, Arc<std::sync::Mutex<Vec<String>>>) {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let store = DetailStore {
            id,
            by_isbn: true,
            by_product_id: true,
            by_asin: false,
            answer,
            fails,
            hangs: false,
            calls: calls.clone(),
            listed: Vec::new(),
        };
        (Arc::new(store), calls)
    }

    /// A store whose catalog search lists `listed` and whose detail lookups
    /// find nothing.
    fn search_store(id: &'static str, listed: Vec<CatalogHit>) -> Arc<dyn ContentSource> {
        Arc::new(DetailStore {
            id,
            by_isbn: true,
            by_product_id: false,
            by_asin: false,
            answer: None,
            fails: false,
            hangs: false,
            calls: Arc::default(),
            listed,
        })
    }

    /// A search hit for "The Sunlit Man" in recording `kind`, carrying
    /// `isbn` when given.
    fn sunlit(
        product: &str,
        kind: bookclerk_source::records::ExpressionKind,
        isbn: Option<&str>,
    ) -> CatalogHit {
        CatalogHit {
            product_id: product.into(),
            title: "The Sunlit Man".into(),
            language: Some("en".into()),
            is_abridged: Some(false),
            work_kind: bookclerk_source::records::WorkKind::Book,
            expression_kind: kind,
            media_kind: bookclerk_source::records::MediaKind::Audio,
            credits: [
                (
                    "Brandon Sanderson",
                    bookclerk_source::records::CreditRole::Author,
                ),
                (
                    "William DeMeritt",
                    bookclerk_source::records::CreditRole::Narrator,
                ),
            ]
            .into_iter()
            .filter_map(|(name, role)| bookclerk_source::records::credit(name, role))
            .collect(),
            identifiers: isbn
                .map(|value| bookclerk_source::records::Identifier {
                    scheme: bookclerk_source::records::IdentifierScheme::Isbn,
                    value: value.into(),
                    marketplace: None,
                })
                .into_iter()
                .collect(),
            ..CatalogHit::default()
        }
    }

    /// A walk goes on from where its cursor pointed when it was looked up,
    /// also when the cursor expires before the stores are asked.
    #[tokio::test]
    async fn a_search_goes_on_from_the_position_looked_up() {
        use bookclerk_source::records::ExpressionKind;

        let mut registry = SourceRegistry::new();
        let mut second = sunlit("b", ExpressionKind::Dramatisation, None);
        second.title = "Sunlit Shores".into();
        registry.register(search_store(
            "walked",
            vec![sunlit("a", ExpressionKind::Narration, None), second],
        ));
        let opts = |cursor| CatalogSearchPageOpts {
            query: "sunlit",
            region: "us",
            page_size: 1,
            cursor,
            sort: CatalogSearchSort::Relevance,
            sort_dir: CatalogSortDir::Desc,
            field: None,
            language: Some("en"),
            all_languages: false,
            filters: CatalogSearchFilters::default(),
        };
        let start = catalog_search_start(&opts(None)).unwrap();
        let first = catalog_search_page_from(&registry, None, opts(None), start)
            .await
            .unwrap();
        let cursor = first.next_cursor.unwrap();
        assert!(catalog_search_start(&opts(Some("s1:unknown"))).is_none());
        let start = catalog_search_start(&opts(Some(&cursor))).unwrap();
        // Another search's position under this name: the cursor is gone.
        let id = cursor.strip_prefix(CURSOR_TOKEN_PREFIX).unwrap();
        cursor_cache().insert(id.to_owned(), SearchCursorV1::beginning("other".into()));
        assert!(catalog_search_start(&opts(Some(&cursor))).is_none());
        let rest = catalog_search_page_from(&registry, None, opts(Some(&cursor)), start)
            .await
            .unwrap();
        assert_eq!(rest.items.len(), 1);
        assert_ne!(rest.items[0].title, first.items[0].title);
    }

    /// A search names the stores that did not answer it, whether they failed
    /// or ran out of time, keeps what the others said, and does not ask a
    /// store whose titles the filters would drop.
    #[tokio::test(start_paused = true)]
    async fn a_search_names_the_stores_that_did_not_answer() {
        use bookclerk_source::records::ExpressionKind;

        let store = |id, fails, listed| DetailStore {
            id,
            by_isbn: false,
            by_product_id: false,
            by_asin: false,
            answer: None,
            fails,
            hangs: false,
            calls: Arc::default(),
            listed,
        };
        let one = || vec![sunlit("a", ExpressionKind::Narration, None)];
        let (down, up) = (store("down", true, Vec::new()), store("up", false, one()));
        let (down_calls, up_calls) = (down.calls.clone(), up.calls.clone());
        let mut registry = SourceRegistry::new();
        registry.register(Arc::new(up));
        registry.register(Arc::new(down));
        registry.register(Arc::new(DetailStore {
            hangs: true,
            ..store("silent", false, Vec::new())
        }));
        let search = |filters: CatalogSearchFilters| CatalogSearchPageOpts {
            query: "sunlit",
            region: "us",
            page_size: 24,
            cursor: None,
            sort: CatalogSearchSort::Relevance,
            sort_dir: CatalogSortDir::Desc,
            field: None,
            language: Some("en"),
            all_languages: false,
            filters,
        };
        let page = catalog_search_page(&registry, None, search(CatalogSearchFilters::default()))
            .await
            .unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.unanswered, ["down", "silent"]);
        assert!(!page.has_more, "a store that failed is not another page");

        let asked = || {
            (
                up_calls.lock().unwrap().len(),
                down_calls.lock().unwrap().len(),
            )
        };
        assert_eq!(asked(), (1, 1));
        for (filters, now) in [
            (
                CatalogSearchFilters {
                    sources: vec!["Up".into()],
                    ..CatalogSearchFilters::default()
                },
                (2, 1),
            ),
            (
                CatalogSearchFilters {
                    exclude_sources: vec!["down".into(), "Silent".into()],
                    ..CatalogSearchFilters::default()
                },
                (3, 1),
            ),
        ] {
            let page = catalog_search_page(&registry, None, search(filters))
                .await
                .unwrap();
            assert_eq!(page.items.len(), 1);
            assert!(page.unanswered.is_empty());
            assert_eq!(asked(), now);
        }
    }

    /// The rows a search for "sunlit" returns, each as its sorted
    /// `source:product` editions.
    async fn sunlit_rows(
        registry: &SourceRegistry,
        pool: Option<&bookclerk_library::LibraryStore>,
    ) -> Vec<Vec<String>> {
        let page = catalog_search_page(
            registry,
            pool,
            CatalogSearchPageOpts {
                query: "sunlit",
                region: "us",
                page_size: 24,
                cursor: None,
                sort: CatalogSearchSort::Relevance,
                sort_dir: CatalogSortDir::Desc,
                field: None,
                language: Some("en"),
                all_languages: false,
                filters: CatalogSearchFilters::default(),
            },
        )
        .await
        .unwrap();
        let mut rows: Vec<Vec<String>> = page
            .items
            .iter()
            .map(|hit| {
                let mut editions: Vec<String> = hit
                    .store_editions
                    .iter()
                    .map(|e| format!("{}:{}", e.source, e.product_id))
                    .collect();
                editions.sort();
                editions
            })
            .collect();
        rows.sort();
        rows
    }

    /// Hits with one title are never merged on it: a narration and a
    /// dramatisation of the book stay two rows, and one narration sold by
    /// two stores becomes one row only when the stores share an ISBN or the
    /// listing pool resolved both listings into one recording.
    #[tokio::test]
    async fn search_merges_one_recording_never_one_title() {
        use bookclerk_source::records::ExpressionKind::{Dramatisation, Narration};
        let mut registry = SourceRegistry::new();
        registry.register(search_store(
            "libro",
            vec![
                sunlit("L1", Narration, None),
                sunlit("L2", Narration, Some("9781938570452")),
            ],
        ));
        registry.register(search_store(
            "chirp",
            vec![
                sunlit("C1", Narration, None),
                sunlit("G1", Dramatisation, None),
                sunlit("C2", Narration, Some("978-1-938570-45-2")),
            ],
        ));
        let separate = |ids: &[&str]| -> Vec<Vec<String>> {
            let mut rows: Vec<Vec<String>> = ids.iter().map(|id| vec![(*id).to_string()]).collect();
            rows.sort();
            rows
        };

        // Without the pool only the shared ISBN joins two listings.
        let mut expected = separate(&["chirp:C1", "chirp:G1", "libro:L1"]);
        expected.push(vec!["chirp:C2".into(), "libro:L2".into()]);
        expected.sort();
        assert_eq!(sunlit_rows(&registry, None).await, expected);

        // The pool resolved L1 and C1 into one edition (their stores' detail
        // pages named one ISBN) and G1 into the dramatisation.
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let now = chrono::Utc::now();
        library
            .record_catalog_listings(&[
                crate::pool::catalog_listing(
                    "libro",
                    "us",
                    &sunlit("L1", Narration, Some("9780000000002")),
                    now,
                ),
                crate::pool::catalog_listing(
                    "chirp",
                    "us",
                    &sunlit("C1", Narration, Some("9780000000002")),
                    now,
                ),
                crate::pool::catalog_listing(
                    "chirp",
                    "us",
                    &sunlit("G1", Dramatisation, Some("9780000000019")),
                    now,
                ),
            ])
            .await
            .unwrap();
        let mut expected = separate(&["chirp:G1"]);
        expected.push(vec!["chirp:C1".into(), "libro:L1".into()]);
        expected.push(vec!["chirp:C2".into(), "libro:L2".into()]);
        expected.sort();
        assert_eq!(sunlit_rows(&registry, Some(&library)).await, expected);
    }

    /// A lean row from `source` with no description, narrators or runtime.
    fn lean_row(source: &str, product_id: &str, isbn: Option<&str>) -> StorefrontCandidate {
        let mut c = cand(None, Some("Author"));
        c.source = source.into();
        c.product_id = product_id.into();
        c.asin = None;
        c.isbn = isbn.map(str::to_string);
        c.store_editions = vec![StoreEdition::new(source, product_id)];
        c.store_rank = None;
        c
    }

    /// A shared ASIN merges two rows even when only one also has an ISBN,
    /// and rows without identifiers keep keys that name their own listing,
    /// so a same-titled recording on a later page is not taken for one
    /// already shown.
    #[test]
    fn search_rows_merge_on_either_identifier_and_keep_listing_keys() {
        let mut map = HashMap::new();
        let mut audible = lean_row("audible", "B0SAME", Some("9781250890009"));
        audible.asin = Some("B0SAME".into());
        upsert_hit(&mut map, audible);
        let mut other = lean_row("other", "o-1", None);
        other.asin = Some("b0same".into());
        upsert_hit(&mut map, other);
        assert_eq!(map.len(), 1, "{:?}", map.keys().collect::<Vec<_>>());

        let mut first_page = HashMap::new();
        upsert_hit(&mut first_page, lean_row("chirp", "c-1", None));
        let mut second_page = HashMap::new();
        upsert_hit(&mut second_page, lean_row("libro", "l-1", None));
        let first: Vec<&String> = first_page.keys().collect();
        let second: Vec<&String> = second_page.keys().collect();
        assert_ne!(first, second);
        assert!(first[0].ends_with("|chirp:c-1"), "{first:?}");
    }

    /// One store's listing of David Baldacci's First Family, read by Ron
    /// McLarty, as the store's catalog reports it (2026-11-22).
    fn first_family(
        source: &str,
        product_id: &str,
        title: &str,
        minutes: i64,
        abridged: bool,
    ) -> StorefrontCandidate {
        let mut c = lean_row(source, product_id, None);
        c.title = title.into();
        c.authors = Some("David Baldacci".into());
        c.narrators = Some("Ron McLarty".into());
        c.length_minutes = Some(minutes);
        c.is_abridged = Some(abridged);
        c.language = Some("English".into());
        c
    }

    /// The six First Family listings from Audible, Chirp and Libro.fm, with
    /// no ISBN on any of them.
    fn first_family_listings() -> Vec<StorefrontCandidate> {
        let mut audible = first_family("audible", "B002V0QCMW", "First Family", 871, false);
        audible.asin = Some("B002V0QCMW".into());
        audible.publisher = Some("Grand Central Publishing".into());
        audible.series = Some("King and Maxwell".into());
        let mut audible_abridged = first_family("audible", "B002V8MHXW", "First Family", 370, true);
        audible_abridged.asin = Some("B002V8MHXW".into());
        audible_abridged.series = Some("King and Maxwell".into());
        // Chirp's search row for the unabridged recording had no series,
        // runtime or publisher before its typeahead asked for them.
        let mut chirp = first_family("chirp", "279927", "First Family", 871, false);
        chirp.publisher = None;
        let chirp_abridged = first_family("chirp", "240409", "First Family (Abridged)", 370, true);
        let libro = first_family("libro", "9781600245497", "First Family", 871, false);
        let libro_abridged = first_family(
            "libro",
            "9781600245466",
            "First Family - Abridged",
            370,
            true,
        );
        vec![
            audible,
            audible_abridged,
            chirp,
            chirp_abridged,
            libro,
            libro_abridged,
        ]
    }

    /// Each row's listings as sorted `store:product` labels, rows sorted.
    fn row_listings(map: &HashMap<String, StorefrontCandidate>) -> Vec<Vec<String>> {
        let mut rows: Vec<Vec<String>> = map
            .values()
            .map(|row| {
                let mut listings: Vec<String> = row
                    .store_editions
                    .iter()
                    .map(|e| format!("{}:{}", e.source, e.product_id))
                    .collect();
                listings.sort();
                listings
            })
            .collect();
        rows.sort();
        rows
    }

    /// The same recording sold by three stores that share no record number
    /// is one row when its work, narrator and runtime match: First Family
    /// shows two rows, the unabridged and the abridged recording, and the
    /// unabridged row takes the runtime and series Chirp's listing lacked.
    #[test]
    fn first_family_merges_into_one_row_per_recording_by_runtime() {
        let mut map = HashMap::new();
        for hit in first_family_listings() {
            upsert_hit(&mut map, hit);
        }
        assert_eq!(
            row_listings(&map),
            vec![
                vec![
                    "audible:B002V0QCMW".to_string(),
                    "chirp:279927".into(),
                    "libro:9781600245497".into(),
                ],
                vec![
                    "audible:B002V8MHXW".to_string(),
                    "chirp:240409".into(),
                    "libro:9781600245466".into(),
                ],
            ]
        );
        let unabridged = map
            .values()
            .find(|row| row.is_abridged == Some(false))
            .unwrap();
        assert_eq!(unabridged.length_minutes, Some(871));
        assert_eq!(unabridged.series.as_deref(), Some("King and Maxwell"));
        assert!(unabridged.publisher.is_some());
    }

    /// With the ISBNs the stores give (Audible for the unabridged recording,
    /// Libro.fm for both, Chirp through its cover file names) the rows are
    /// the same, and every order of arrival gives them.
    #[test]
    fn first_family_merges_the_same_with_store_isbns_in_any_order() {
        let mut listings = first_family_listings();
        for c in &mut listings {
            let isbn = match c.product_id.as_str() {
                "B002V0QCMW" | "279927" | "9781600245497" => Some("9781600245497"),
                "240409" | "9781600245466" => Some("9781600245466"),
                _ => None,
            };
            c.isbn = isbn.map(str::to_string);
        }
        for rotation in 0..listings.len() {
            let mut map = HashMap::new();
            let mut order = listings.clone();
            order.rotate_left(rotation);
            for hit in order {
                upsert_hit(&mut map, hit);
            }
            assert_eq!(row_listings(&map).len(), 2, "rotation {rotation}");
        }
    }

    /// A merged row shows the publisher most of its stores name, whichever
    /// store arrived first; on a tie the first name stays.
    #[test]
    fn a_merged_row_shows_the_publisher_most_stores_name() {
        let publisher = |order: &[(&str, &str, Option<&str>)]| {
            let mut map = HashMap::new();
            for (source, product, name) in order {
                let mut hit = first_family(source, product, "First Family", 871, false);
                hit.publisher = name.map(str::to_string);
                upsert_hit(&mut map, hit);
            }
            assert_eq!(map.len(), 1);
            map.into_values().next().unwrap().publisher
        };
        let audible = ("audible", "B002V0QCMW", Some("Grand Central Publishing"));
        let chirp = ("chirp", "279927", Some("Hachette Audio"));
        let libro = ("libro", "9781600245497", Some("hachette audio "));
        for order in [
            [audible, chirp, libro],
            [chirp, audible, libro],
            [libro, chirp, audible],
        ] {
            let shown = publisher(&order).unwrap();
            assert!(shown.eq_ignore_ascii_case(shown.trim()));
            assert_eq!(shown.trim().to_lowercase(), "hachette audio", "{order:?}");
        }
        // A tie keeps the first name; a listing that names none has no vote.
        let chirp_silent = ("chirp", "279927", None);
        assert_eq!(
            publisher(&[audible, chirp]).as_deref(),
            Some("Grand Central Publishing")
        );
        assert_eq!(
            publisher(&[chirp_silent, libro, audible]).as_deref(),
            Some("hachette audio")
        );
    }

    /// What tells two listings apart keeps them apart even when the title,
    /// author, narrator and runtime match.
    #[test]
    fn a_runtime_match_never_merges_listings_something_tells_apart() {
        let base = || first_family("chirp", "279927", "First Family", 871, false);
        let other = || first_family("libro", "9781600245497", "First Family", 871, false);
        let rows = |a: StorefrontCandidate, b: StorefrontCandidate| {
            let mut map = HashMap::new();
            upsert_hit(&mut map, a);
            upsert_hit(&mut map, b);
            map.len()
        };
        assert_eq!(rows(base(), other()), 1);
        // Runtimes too far apart.
        let mut longer = other();
        longer.length_minutes = Some(871 + crate::candidates::RUNTIME_TOLERANCE_MINUTES + 1);
        assert_eq!(rows(base(), longer), 2);
        // A runtime missing on one side.
        let mut unknown = other();
        unknown.length_minutes = None;
        assert_eq!(rows(base(), unknown), 2);
        // Another narrator.
        let mut narrator = other();
        narrator.narrators = Some("Someone Else".into());
        assert_eq!(rows(base(), narrator), 2);
        // Two different ISBNs.
        let (mut a, mut b) = (base(), other());
        a.isbn = Some("9781600245497".into());
        b.isbn = Some("9781600245466".into());
        assert_eq!(rows(a, b), 2);
        // Abridged against unabridged.
        let mut abridged = other();
        abridged.is_abridged = Some(true);
        assert_eq!(rows(base(), abridged), 2);
        // Another language.
        let mut spanish = other();
        spanish.language = Some("Spanish".into());
        assert_eq!(rows(base(), spanish), 2);
        // The pool placed them in two recordings.
        let (mut a, mut b) = (base(), other());
        a.expression_id = Some("e1".into());
        b.expression_id = Some("e2".into());
        assert_eq!(rows(a, b), 2);
        // Two products of one store with two different subtitles.
        let (mut a, mut b) = (base(), other());
        b.source = "chirp".into();
        b.product_id = "999".into();
        b.store_editions = vec![StoreEdition::new("chirp", "999")];
        a.subtitle = Some("A Novel".into());
        b.subtitle = Some("King and Maxwell, Book 1".into());
        assert_eq!(rows(a, b), 2);
        // Another book of the same length by the same narrator.
        let mut other_book = other();
        other_book.title = "Last Family".into();
        assert_eq!(rows(base(), other_book), 2);
    }

    /// One store selling one recording as two products (two distributors
    /// delivered it) is one row: Chirp lists Cyril Taylor-Carr's *Aleister
    /// Crowley* from Icon Audio Arts and from Author's Republic, 2 seconds
    /// apart, and only one of them carries the subtitle and an ISBN; the
    /// row takes both. His other book of that title, 7 minutes shorter,
    /// stays a row of its own.
    #[test]
    fn one_stores_two_products_of_one_recording_are_one_row() {
        let crowley = |product: &str, ms: i64, publisher: &str| {
            let mut c = first_family("chirp", product, "Aleister Crowley", 0, false);
            c.authors = Some("Cyril Taylor-Carr".into());
            c.narrators = Some("Cyril Taylor-Carr".into());
            c.length_minutes = Some(ms / 60_000);
            c.publisher = Some(publisher.into());
            c.series = None;
            c.series_index = None;
            c
        };
        let mut icon = crowley("586281", 11_696_095, "Icon Audio Arts");
        icon.subtitle = Some("Audience With Evil".into());
        let mut republic = crowley("616932", 11_698_446, "Author's Republic");
        republic.isbn = Some("9798823417617".into());
        let incarnate = crowley("624334", 11_229_416, "Author's Republic");
        for order in [
            [icon.clone(), republic.clone(), incarnate.clone()],
            [incarnate.clone(), republic.clone(), icon.clone()],
            [republic.clone(), incarnate.clone(), icon.clone()],
        ] {
            let mut map = HashMap::new();
            for hit in order {
                upsert_hit(&mut map, hit);
            }
            // A row keeps one edition per store, the first to arrive.
            let rows = row_listings(&map);
            assert_eq!(rows.len(), 2, "{rows:?}");
            assert!(rows.contains(&vec!["chirp:624334".to_string()]), "{rows:?}");
            let merged = map.values().find(|row| row.product_id != "624334").unwrap();
            assert_eq!(merged.isbn.as_deref(), Some("9798823417617"));
            assert_eq!(merged.subtitle.as_deref(), Some("Audience With Evil"));
        }
    }

    /// The series filter keeps every store's spelling of the series.
    #[test]
    fn the_series_filter_matches_every_spelling_of_a_series() {
        let filters = CatalogSearchFilters {
            series: vec!["King and Maxwell".into()],
            ..Default::default()
        };
        for series in ["King and Maxwell", "King & Maxwell", "king & maxwell"] {
            let mut c = first_family("chirp", "279927", "First Family", 871, false);
            c.series = Some(series.into());
            assert!(passes_filters(&c, &filters), "{series}");
        }
        let mut c = first_family("chirp", "279927", "First Family", 871, false);
        c.series = Some("Camel Club".into());
        assert!(!passes_filters(&c, &filters));
    }

    /// Lookups of a store that declared only `detailByIsbn`.
    const ISBN_ONLY: DetailLookups = DetailLookups {
        by_isbn: true,
        by_product_id: false,
    };

    /// Lookups of a store that declared both, as Libro.fm does.
    const BOTH: DetailLookups = DetailLookups {
        by_isbn: true,
        by_product_id: true,
    };

    /// Lookups of a store that declared only `detailByProductId`.
    const PRODUCT_ONLY: DetailLookups = DetailLookups {
        by_isbn: false,
        by_product_id: true,
    };

    #[test]
    fn enrich_key_prefers_the_isbn_then_the_providers_own_listing() {
        let with_isbn = lean_row("chirp", "c1", Some("9780000000001"));
        assert_eq!(
            enrich_key_for(&with_isbn, "libro", ISBN_ONLY),
            Some(EnrichKey::Isbn("9780000000001".into()))
        );
        let mut listed_at_provider = lean_row("chirp", "c1", None);
        listed_at_provider
            .store_editions
            .push(StoreEdition::new("libro", "libro-42"));
        assert_eq!(
            enrich_key_for(&listed_at_provider, "libro", BOTH),
            Some(EnrichKey::Product("libro-42".into()))
        );
        assert_eq!(
            enrich_key_for(&lean_row("libro", "libro-7", None), "libro", BOTH),
            Some(EnrichKey::Product("libro-7".into()))
        );
        // A store that declared only ISBN lookups is never sent its own ids.
        assert_eq!(
            enrich_key_for(&listed_at_provider, "libro", ISBN_ONLY),
            None
        );
        assert_eq!(
            enrich_key_for(&lean_row("chirp", "c1", None), "libro", BOTH),
            None
        );
    }

    /// A store that answers only its own product ids is asked for the rows
    /// it listed, never by ISBN; a store with no lookup is asked nothing.
    #[test]
    fn enrich_key_asks_a_product_store_only_for_its_own_listings() {
        let mut listed = lean_row("chirp", "c1", Some("9780000000001"));
        listed
            .store_editions
            .push(StoreEdition::new("graphicaudio", "1716"));
        assert_eq!(
            enrich_key_for(&listed, "graphicaudio", PRODUCT_ONLY),
            Some(EnrichKey::Product("1716".into()))
        );
        assert_eq!(
            enrich_key_for(
                &lean_row("chirp", "c1", Some("9780000000001")),
                "graphicaudio",
                PRODUCT_ONLY
            ),
            None
        );
        let none = DetailLookups {
            by_isbn: false,
            by_product_id: false,
        };
        assert_eq!(enrich_key_for(&listed, "graphicaudio", none), None);
    }

    /// A lean row from a store that declared only `detailByProductId` is
    /// filled from that store's own product page.
    #[tokio::test]
    async fn page_enrich_fills_a_row_from_the_store_that_listed_it() {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let store: Arc<dyn ContentSource> = Arc::new(DetailStore {
            id: "graphicaudio",
            by_isbn: false,
            by_product_id: true,
            by_asin: false,
            answer: Some(CatalogHit {
                product_id: "1716".into(),
                title: "Mistborn".into(),
                description: Some("From the product page.".into()),
                work_kind: bookclerk_source::records::WorkKind::Book,
                expression_kind: bookclerk_source::records::ExpressionKind::Dramatisation,
                media_kind: bookclerk_source::records::MediaKind::Audio,
                ..CatalogHit::default()
            }),
            fails: false,
            hangs: false,
            calls: calls.clone(),
            listed: Vec::new(),
        });
        let mut ranked = vec![
            (
                String::from("soft:mistborn"),
                lean_row("graphicaudio", "1716", None),
            ),
            // Another store's row with an ISBN: a product-only store has no
            // key for it.
            (
                String::from("isbn:9780000000001"),
                lean_row("chirp", "c1", Some("9780000000001")),
            ),
        ];
        enrich_page_from(&[store], &mut ranked).await;
        assert_eq!(*calls.lock().unwrap(), vec!["product:1716"]);
        assert_eq!(
            ranked[0].1.description.as_deref(),
            Some("From the product page.")
        );
        assert!(ranked[1].1.description.is_none());
    }

    #[tokio::test]
    async fn page_enrich_asks_declared_stores_in_order_until_one_answers() {
        let (first, first_calls) = detail_store("alpha", None);
        let (second, second_calls) = detail_store(
            "beta",
            Some(CatalogHit {
                product_id: "beta-1".into(),
                title: "Adventure".into(),
                description: Some("A long blurb.".into()),
                length_minutes: Some(600),
                work_kind: bookclerk_source::records::WorkKind::Book,
                expression_kind: bookclerk_source::records::ExpressionKind::Narration,
                media_kind: bookclerk_source::records::MediaKind::Audio,
                ..CatalogHit::default()
            }),
        );
        let mut ranked = vec![
            (
                String::from("isbn:9780000000001"),
                lean_row("chirp", "c1", Some("9780000000001")),
            ),
            // No ISBN and no listing at either store: nobody is asked.
            (String::from("soft:x"), lean_row("chirp", "c2", None)),
        ];
        enrich_page_from(&[first, second], &mut ranked).await;

        assert_eq!(*first_calls.lock().unwrap(), vec!["isbn:9780000000001"]);
        assert_eq!(*second_calls.lock().unwrap(), vec!["isbn:9780000000001"]);
        let enriched = &ranked[0].1;
        assert_eq!(enriched.description.as_deref(), Some("A long blurb."));
        assert_eq!(enriched.length_minutes, Some(600));
        assert!(enriched
            .store_editions
            .iter()
            .any(|ed| ed.source == "beta" && ed.product_id == "beta-1"));
        assert!(ranked[1].1.description.is_none());
    }

    #[tokio::test]
    async fn page_enrich_skips_full_rows_and_runs_without_providers() {
        let (store, calls) = detail_store("alpha", None);
        let mut full = lean_row("chirp", "c1", Some("9780000000001"));
        full.description = Some("Blurb".into());
        full.narrators = Some("Reader".into());
        full.length_minutes = Some(60);
        full.is_abridged = Some(false);
        let mut ranked = vec![(String::from("isbn:9780000000001"), full)];
        enrich_page_from(&[store], &mut ranked).await;
        assert!(calls.lock().unwrap().is_empty());

        let mut lean = vec![(
            String::from("isbn:9780000000002"),
            lean_row("chirp", "c3", Some("9780000000002")),
        )];
        enrich_page_from(&[], &mut lean).await;
        assert!(lean[0].1.description.is_none());
    }

    #[tokio::test]
    async fn page_enrich_skips_a_failing_store_and_uses_a_listing_product_id() {
        let (broken, broken_calls) = detail_store_with("alpha", None, true);
        let (listing, listing_calls) = detail_store(
            "beta",
            Some(CatalogHit {
                product_id: "beta-9".into(),
                title: "Adventure".into(),
                description: Some("From beta.".into()),
                work_kind: bookclerk_source::records::WorkKind::Book,
                expression_kind: bookclerk_source::records::ExpressionKind::Narration,
                media_kind: bookclerk_source::records::MediaKind::Audio,
                ..CatalogHit::default()
            }),
        );
        // No ISBN: alpha has no key for the row, beta listed it itself.
        let mut row = lean_row("chirp", "c1", None);
        row.store_editions.push(StoreEdition::new("beta", "beta-9"));
        let mut ranked = vec![(String::from("soft:adventure"), row)];
        enrich_page_from(&[broken.clone(), listing], &mut ranked).await;
        assert!(broken_calls.lock().unwrap().is_empty());
        assert_eq!(*listing_calls.lock().unwrap(), vec!["product:beta-9"]);
        assert_eq!(ranked[0].1.description.as_deref(), Some("From beta."));

        // A store that errors leaves the row as it was.
        let mut lean = vec![(
            String::from("isbn:9780000000003"),
            lean_row("chirp", "c4", Some("9780000000003")),
        )];
        enrich_page_from(&[broken], &mut lean).await;
        assert_eq!(*broken_calls.lock().unwrap(), vec!["isbn:9780000000003"]);
        assert!(lean[0].1.description.is_none());
    }

    #[test]
    fn relevance_follows_store_rank_and_rating_ties_break_on_it() {
        let make = |id: &str, rank: Option<u32>| -> (String, StorefrontCandidate) {
            let mut c = cand(None, Some(id));
            c.product_id = id.into();
            c.title = id.into();
            c.rating_overall = Some(4.5);
            c.rating_count = Some(100);
            c.store_rank = rank;
            (id.into(), c)
        };
        let order = |rows: &[(String, StorefrontCandidate)]| -> Vec<String> {
            rows.iter().map(|(k, _)| k.clone()).collect()
        };
        let rows = || {
            vec![
                make("none", None),
                make("third", Some(3)),
                make("first", Some(1)),
            ]
        };

        let mut relevance = rows();
        rank_candidates(
            &mut relevance,
            CatalogSearchSort::Relevance,
            CatalogSortDir::Desc,
            "q",
            "en",
        );
        assert_eq!(order(&relevance), vec!["first", "third", "none"]);

        let mut rating = rows();
        rank_candidates(
            &mut rating,
            CatalogSearchSort::Rating,
            CatalogSortDir::Desc,
            "q",
            "en",
        );
        assert_eq!(order(&rating), vec!["first", "third", "none"]);
    }

    #[test]
    fn merged_rows_keep_the_best_store_rank() {
        let mut a = lean_row("audible", "B1", None);
        a.store_rank = Some(7);
        let mut b = lean_row("chirp", "c1", None);
        b.store_rank = Some(3);
        merge_candidate_metadata(&mut a, &b);
        assert_eq!(a.store_rank, Some(3));
        let mut unranked = lean_row("libro", "l1", None);
        merge_candidate_metadata(&mut unranked, &a);
        assert_eq!(unranked.store_rank, Some(3));
    }

    #[test]
    fn legacy_cursor_rows_read_audible_rank_as_store_rank() {
        let mut row = serde_json::to_value(lean_row("audible", "B1", None)).unwrap();
        row.as_object_mut()
            .unwrap()
            .insert(String::from("audible_rank"), serde_json::json!(4));
        let back: StorefrontCandidate = serde_json::from_value(row).unwrap();
        assert_eq!(back.store_rank, Some(4));
    }
}
