//! Public bibliographic metadata for title detail dialogs.
//!
//! Prefer a metadata-provider record (the Audnexus plugin) when an ASIN is
//! known; otherwise try a confident match from title/author/ISBN through the
//! plugins that know ASINs. A store that declared `detailByAsin` then adds
//! what it says of that ASIN, its readers' rating among it. When those miss
//! or stay sparse (common for storefront search hits), fill gaps from the
//! stores' own catalog details: first the stores that listed the title and
//! declared `detailByProductId`, by the product ids they gave it, then the
//! stores that declared `detailByIsbn`, by the title's ISBN. Used by
//! Discover, Wishlist, and Library detail views (commerce links stay on a
//! separate purchase-hints path).
//!
//! Written reviews are loaded on demand via [`resolve_title_reviews`]
//! (paginated) so title-meta / shelf expand stay light.

use bookclerk_config::task::JoinSetExt as _;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use bookclerk_enrich::{
    asin_stores, enrichment_for_asin_checked, lookup_by_metadata, Enrichment, MatchQuery,
    MetadataProviders, ProviderCoverage, DEFAULT_ENRICH_MIN_CONFIDENCE,
};
use bookclerk_plugin_sdk::{CustomerReview, CustomerReviewSort, ListReviewsParams};
use bookclerk_source::{CatalogHit, ContentSource, SourceRegistry};

use crate::error::Result;
use crate::identity::StoreEdition;
use crate::ttl_cache::{cache_key, TtlCache};

/// Process-wide TTL cache of settled title-meta answers (6 hours, 512
/// entries): every provider and planned store answered, so asking again
/// would find the same.
fn title_meta_cache() -> &'static TtlCache<Option<TitleMeta>> {
    static CACHE: OnceLock<TtlCache<Option<TitleMeta>>> = OnceLock::new();
    // Bump key prefix below when the payload shape changes.
    CACHE.get_or_init(|| TtlCache::new(Duration::from_secs(6 * 60 * 60), 512))
}

/// How long an unsettled title-meta answer is remembered before the
/// providers and stores are asked again.
///
/// Short, so a failed or slow store or provider is retried within a minute,
/// yet long enough that a title asked about repeatedly (each card of a
/// shelf, the dialog, a batch's late query) costs a failing store at most
/// one call a minute.
pub const TITLE_META_RETRY_TTL: Duration = Duration::from_secs(60);

/// Process-wide TTL cache of unsettled title-meta answers
/// ([`TITLE_META_RETRY_TTL`], 512 entries): a provider or store failed, or
/// the store fill timed out, so the answer may be missing a record.
fn title_meta_retry_cache() -> &'static TtlCache<Option<TitleMeta>> {
    static CACHE: OnceLock<TtlCache<Option<TitleMeta>>> = OnceLock::new();
    CACHE.get_or_init(|| TtlCache::new(TITLE_META_RETRY_TTL, 512))
}

/// Whether a title-meta answer is final or may change when asked again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settlement {
    /// Every metadata provider and every planned store answered (or the
    /// first store in order had a record), so a miss or a sparse record is
    /// the real answer; cached for six hours.
    Settled,
    /// A provider or store call failed or ran out of time; the answer may be
    /// missing a record, so it is remembered only for
    /// [`TITLE_META_RETRY_TTL`].
    Unsettled,
}

impl Settlement {
    /// Both steps together: settled only when both are.
    ///
    /// # Arguments
    ///
    /// * `other` - The other step's settlement.
    ///
    /// # Returns
    ///
    /// [`Settlement::Settled`] when both are settled.
    #[must_use]
    pub fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Settled, Self::Settled) => Self::Settled,
            (Self::Unsettled, _) | (_, Self::Unsettled) => Self::Unsettled,
        }
    }
}

impl From<ProviderCoverage> for Settlement {
    fn from(coverage: ProviderCoverage) -> Self {
        match coverage {
            ProviderCoverage::Complete => Self::Settled,
            ProviderCoverage::Partial => Self::Unsettled,
        }
    }
}

/// A title-meta answer and whether it is final.
#[derive(Debug, Clone)]
pub struct TitleMetaAnswer {
    /// The metadata, or `None` when nothing matched.
    pub meta: Option<TitleMeta>,
    /// Whether asking again could find more (see [`Settlement`]).
    pub settlement: Settlement,
}

/// Process-wide TTL cache of paginated customer review pages (30 minutes, 256 entries).
fn title_reviews_cache() -> &'static TtlCache<TitleReviewsPage> {
    static CACHE: OnceLock<TtlCache<TitleReviewsPage>> = OnceLock::new();
    CACHE.get_or_init(|| TtlCache::new(Duration::from_secs(30 * 60), 256))
}

/// Query for public title metadata.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct TitleMetaQuery {
    /// Display title as shown on the storefront or library card.
    #[serde(default)]
    #[schema(example = "The Left Hand of Darkness")]
    pub title: String,
    /// Comma-separated author names when the storefront provides them.
    #[schema(example = "Ursula K. Le Guin")]
    pub authors: Option<String>,
    /// Audible / Amazon ASIN when this edition is sold on Audible.
    #[schema(example = "B002V0QK4C")]
    pub asin: Option<String>,
    /// Canonical ISBN-13 (or ISBN-10 normalized) when published.
    #[schema(example = "9780441478125")]
    pub isbn: Option<String>,
    /// Comma-separated narrator names when known.
    #[schema(example = "George Guidall")]
    pub narrators: Option<String>,
    /// Audiobook runtime in whole minutes when known.
    #[schema(example = 560)]
    pub length_minutes: Option<i64>,
    /// Marketplace / region code (`us`, `uk`, …) for catalog lookups.
    #[serde(default = "default_region")]
    #[schema(example = "us")]
    pub region: String,
    /// Store editions that listed this title (the search hit's or card's
    /// `store_editions`), at most 16. A sparse record is filled from each of
    /// these stores that declared `detailByProductId`, by the product id it
    /// gave the title, before the stores that declared `detailByIsbn` are
    /// asked by ISBN.
    #[serde(default)]
    pub store_editions: Vec<StoreEdition>,
}

/// Most store editions one title-meta query may name; the API rejects more
/// (keep [`TitleMetaQuery::store_editions`]'s doc in step).
pub const TITLE_META_MAX_STORE_EDITIONS: usize = 16;

/// Most storefront catalog-detail lookups one title-meta fill makes, so a
/// query naming many editions cannot fan out across every guest.
const STORE_FILL_MAX_LOOKUPS: usize = 3;

/// Most of [`STORE_FILL_MAX_LOOKUPS`] the listing stores' product lookups
/// may take, so the ISBN stores always keep a turn.
const STORE_FILL_MAX_PRODUCT_LOOKUPS: usize = 2;

/// Wall-clock budget for one title-meta fill's storefront lookups together,
/// so a slow guest cannot stall a dialog or a batch.
const STORE_FILL_TIMEOUT: Duration = Duration::from_millis(3500);

/// Marketplace default (`us`) when a title-meta or reviews query omits `region`.
fn default_region() -> String {
    String::from("us")
}

/// Bibliographic fields suitable for an Audible-style detail panel.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct TitleMeta {
    /// Audible / Amazon ASIN when this edition is sold on Audible.
    #[schema(example = "B002V0QK4C")]
    pub asin: Option<String>,
    /// Display title as shown on the storefront or library card.
    #[schema(example = "The Left Hand of Darkness")]
    pub title: Option<String>,
    /// Optional subtitle when the catalog distinguishes it from the title.
    #[schema(example = "A Hainish Novel")]
    pub subtitle: Option<String>,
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
    #[schema(example = "4")]
    pub series_index: Option<String>,
    /// Canonical ISBN-13 (or ISBN-10 normalized) when published.
    #[schema(example = "9780441478125")]
    pub isbn: Option<String>,
    /// HTTPS URL for cover art when the catalog exposes one.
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
    /// Publisher or storefront synopsis; may be truncated for embeddings.
    #[schema(
        example = "An envoy to the planet Gethen must win the trust of a people who have no fixed gender."
    )]
    pub description: Option<String>,
    /// Publisher imprint as reported by the catalog.
    #[schema(example = "Blackstone Publishing")]
    pub publisher: Option<String>,
    /// Audiobook runtime in whole minutes when known.
    #[schema(example = 560)]
    pub length_minutes: Option<i64>,
    /// Publication date string from the catalog (ISO or storefront format).
    #[schema(example = "2005-06-21")]
    pub published_at: Option<String>,
    /// Genre / subject tags as a single delimited string when known.
    #[schema(example = "Science Fiction & Fantasy; Science Fiction")]
    pub categories: Option<String>,
    /// BCP-47 / storefront language code (`en`, `de`, …) when known.
    #[schema(example = "en")]
    pub language: Option<String>,
    /// `Some(true)` abridged / `Some(false)` unabridged when the storefront said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = false)]
    pub is_abridged: Option<bool>,
    /// The genre vocabulary concepts [`Self::categories`] resolve to, most
    /// specific only, as a library work's details list them, so a dialog
    /// shows the same normalized genres for a store record as for a work.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub genre_concepts: Vec<crate::GenreConcept>,
    /// The ASIN and ISBN of the record that supplied [`Self::cover_url`],
    /// once records were merged: another record may have filled the
    /// answer's own ids, and the cover still belongs to the record it came
    /// from. `None` when the answer is one record ([`Self::cover_ids`]).
    /// Never sent.
    #[serde(skip)]
    pub cover_source_ids: Option<Vec<String>>,
    /// Audible community overall rating (0–5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 4.5)]
    pub rating_overall: Option<f64>,
    /// Narration / performance sub-score when the storefront splits ratings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 4.7)]
    pub rating_performance: Option<f64>,
    /// Story / content sub-score when the storefront splits ratings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 4.3)]
    pub rating_story: Option<f64>,
    /// Count of star ratings (Audible `num_ratings`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 12840)]
    pub rating_count: Option<i64>,
    /// Count of written reviews (Audible `num_reviews`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 1932)]
    pub review_count: Option<i64>,
    /// Deprecated: reviews load via `/api/discover/title-reviews`. Kept empty
    /// for older clients; prefer the paginated reviews endpoint.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reviews: Vec<TitleReview>,
}

/// Query for a page of customer reviews.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct TitleReviewsQuery {
    /// Audible / Amazon ASIN when this edition is sold on Audible.
    #[schema(example = "B002V0QK4C")]
    pub asin: String,
    /// Marketplace / region code (`us`, `uk`, …) for catalog lookups.
    #[serde(default = "default_region")]
    #[schema(example = "us")]
    pub region: String,
    /// 1-based page index.
    #[serde(default = "default_reviews_page")]
    #[schema(example = 1)]
    pub page: u32,
    /// Page size (clamped server-side to 1..=20).
    #[serde(default = "default_reviews_page_size")]
    #[schema(example = 10)]
    pub page_size: u32,
    /// `MostHelpful` (default) or `MostRecent`.
    #[serde(default = "default_reviews_sort")]
    #[schema(example = "MostHelpful")]
    pub sort_by: String,
}

/// First reviews page (1-based) when the client omits `page`.
fn default_reviews_page() -> u32 {
    1
}

/// Default reviews page size (5); the handler still clamps to 1..=20.
fn default_reviews_page_size() -> u32 {
    5
}

/// Default reviews sort (`MostHelpful`) when the client omits `sort_by`.
fn default_reviews_sort() -> String {
    String::from("MostHelpful")
}

/// One page of title reviews for infinite scroll.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct TitleReviewsPage {
    /// Audible / Amazon ASIN when this edition is sold on Audible.
    #[schema(example = "B002V0QK4C")]
    pub asin: String,
    /// 1-based page index for this reviews / list request.
    #[schema(example = 1)]
    pub page: u32,
    /// Maximum number of items returned in this page.
    #[schema(example = 10)]
    pub page_size: u32,
    /// When true, another page is available by incrementing [`Self::page`].
    #[schema(example = true)]
    pub has_more: bool,
    /// Remote sort key for reviews (`MostHelpful` or `MostRecent`, as applied).
    #[schema(example = "MostHelpful")]
    pub sort_by: String,
    /// Review rows on this page.
    pub reviews: Vec<TitleReview>,
}

/// One customer review for the title detail panel.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct TitleReview {
    /// Stable identifier for this item.
    #[schema(example = "R3K2M9P1Q7X4Z")]
    pub id: Option<String>,
    /// Display title as shown on the storefront or library card.
    #[schema(example = "Still the best")]
    pub title: Option<String>,
    /// Full review text from the storefront.
    #[schema(example = "Guidall's narration carries the quiet of Winter; I listened twice.")]
    pub body: String,
    /// Display name of the review author on the storefront.
    #[schema(example = "Dana")]
    pub author_name: Option<String>,
    /// Overall star rating for this review when present.
    #[schema(example = 5)]
    pub overall_rating: Option<i64>,
    /// Narration sub-rating for this review when present.
    #[schema(example = 5)]
    pub performance_rating: Option<i64>,
    /// Story sub-rating for this review when present.
    #[schema(example = 4)]
    pub story_rating: Option<i64>,
    /// When the review was submitted (storefront timestamp string).
    #[schema(example = "2026-02-11")]
    pub submitted_at: Option<String>,
}

impl From<CustomerReview> for TitleReview {
    fn from(r: CustomerReview) -> Self {
        Self {
            id: r.review_id,
            title: r.title,
            body: r.body,
            author_name: r.author_name,
            overall_rating: r.rating_overall.map(i64::from),
            performance_rating: r.rating_performance.map(i64::from),
            story_rating: r.rating_story.map(i64::from),
            submitted_at: r.submitted_at,
        }
    }
}

impl TitleMeta {
    /// The ids that name the book [`Self::cover_url`] shows: the record it
    /// came from once records were merged, else the answer's own ASIN and
    /// ISBN.
    ///
    /// # Returns
    ///
    /// The ids, trimmed, never empty strings.
    #[must_use]
    pub fn cover_ids(&self) -> Vec<&str> {
        match &self.cover_source_ids {
            Some(ids) => ids.iter().map(String::as_str).collect(),
            None => record_ids(self),
        }
    }

    /// Puts the record's language and genres in the library's spelling: the
    /// language as a primary code (`english` becomes `en`) and the genre
    /// text resolved to vocabulary concepts in [`Self::genre_concepts`].
    pub(crate) fn normalize(&mut self) {
        if let Some(code) = self
            .language
            .as_deref()
            .and_then(bookclerk_resolve::normalize_language)
        {
            self.language = Some(code);
        }
        self.genre_concepts = crate::genre_concepts_of_text(self.categories.as_deref());
    }

    /// Copies Audnexus / catalog enrichment into a detail-panel payload (ratings stay unset).
    fn from_enrichment(e: Enrichment) -> Self {
        Self {
            cover_path: None,
            asin: Some(e.asin).filter(|s| !s.is_empty()),
            title: Some(e.title).filter(|s| !s.is_empty()),
            subtitle: e.subtitle,
            authors: e.authors,
            narrators: e.narrators,
            series: e.series,
            series_index: e.series_index,
            isbn: e.isbn,
            cover_url: e.cover_url,
            // Keep store HTML; the UI sanitizes to a safe tag subset for render.
            description: e.description,
            publisher: e.publisher,
            length_minutes: e.length_minutes,
            published_at: e.published_at,
            categories: e.categories,
            language: e.language,
            is_abridged: None,
            rating_overall: None,
            rating_performance: None,
            rating_story: None,
            rating_count: None,
            review_count: None,
            genre_concepts: Vec::new(),
            cover_source_ids: None,
            reviews: Vec::new(),
        }
    }

    /// Puts what a store says of the title's own ASIN in: its readers' rating
    /// as a whole when it gives one, and otherwise only what is missing.
    fn with_asin_detail(mut self, detail: Self) -> Self {
        if detail.rating_overall.is_some() {
            self.rating_overall = detail.rating_overall;
            self.rating_performance = detail.rating_performance;
            self.rating_story = detail.rating_story;
            self.rating_count = detail.rating_count;
            self.review_count = detail.review_count;
        }
        merge_title_meta(Some(self), detail)
    }

    /// Copies a storefront [`CatalogHit`] (Libro HTML/JSON-LD) into a detail-panel payload.
    fn from_catalog_hit(hit: CatalogHit) -> Self {
        let (authors, narrators) = (hit.authors(), hit.narrators());
        let (series, series_index) = (hit.series(), hit.series_index());
        let (asin, isbn) = (hit.asin(), hit.isbn());
        Self {
            cover_path: None,
            asin: asin.filter(|s| !s.is_empty()),
            title: Some(hit.title).filter(|s| !s.is_empty()),
            subtitle: hit.subtitle,
            authors,
            narrators,
            series,
            series_index,
            isbn,
            cover_url: hit.cover_url,
            description: hit.description,
            publisher: hit.publisher,
            length_minutes: hit.length_minutes,
            published_at: hit.published_at,
            categories: hit.categories,
            language: hit.language,
            is_abridged: hit.is_abridged,
            rating_overall: hit.rating_overall,
            rating_performance: hit.rating_performance,
            rating_story: hit.rating_story,
            rating_count: hit.rating_count,
            review_count: hit.review_count,
            genre_concepts: Vec::new(),
            cover_source_ids: None,
            reviews: Vec::new(),
        }
    }
}

/// True when the option holds a non-empty trimmed string.
fn non_empty(s: Option<&String>) -> bool {
    s.map(|v| !v.trim().is_empty()).unwrap_or(false)
}

/// True when the providers left gaps a storefront detail fetch can fill.
fn title_meta_needs_store_fill(meta: Option<&TitleMeta>) -> bool {
    match meta {
        None => true,
        Some(m) => {
            !non_empty(m.description.as_ref())
                || !non_empty(m.narrators.as_ref())
                || m.length_minutes.is_none()
                || !non_empty(m.categories.as_ref())
                || m.is_abridged.is_none()
        }
    }
}

/// One record's own ASIN and ISBN, trimmed, without empty ones.
fn record_ids(meta: &TitleMeta) -> Vec<&str> {
    [meta.asin.as_deref(), meta.isbn.as_deref()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .collect()
}

/// Fills missing bibliographic fields from `fill` without overwriting set
/// values. The cover keeps the ids of the record it came from
/// ([`TitleMeta::cover_source_ids`]), since `fill` may supply ids for
/// another book than the one the cover shows.
fn merge_title_meta(base: Option<TitleMeta>, fill: TitleMeta) -> TitleMeta {
    let Some(mut b) = base else {
        return fill;
    };
    let owned = |ids: Vec<&str>| ids.into_iter().map(str::to_string).collect::<Vec<_>>();
    if non_empty(b.cover_url.as_ref()) {
        if b.cover_source_ids.is_none() {
            b.cover_source_ids = Some(owned(record_ids(&b)));
        }
    } else if non_empty(fill.cover_url.as_ref()) {
        b.cover_source_ids = Some(owned(fill.cover_ids()));
    }
    if !non_empty(b.title.as_ref()) {
        b.title = fill.title;
    }
    if !non_empty(b.subtitle.as_ref()) {
        b.subtitle = fill.subtitle;
    }
    if !non_empty(b.authors.as_ref()) {
        b.authors = fill.authors;
    }
    if !non_empty(b.narrators.as_ref()) {
        b.narrators = fill.narrators;
    }
    if !non_empty(b.series.as_ref()) {
        b.series = fill.series;
    }
    if !non_empty(b.series_index.as_ref()) {
        b.series_index = fill.series_index;
    }
    if !non_empty(b.isbn.as_ref()) {
        b.isbn = fill.isbn;
    }
    if !non_empty(b.cover_url.as_ref()) {
        b.cover_url = fill.cover_url;
    }
    if !non_empty(b.description.as_ref()) {
        b.description = fill.description;
    }
    if !non_empty(b.publisher.as_ref()) {
        b.publisher = fill.publisher;
    }
    if b.length_minutes.is_none() {
        b.length_minutes = fill.length_minutes;
    }
    if !non_empty(b.published_at.as_ref()) {
        b.published_at = fill.published_at;
    }
    if !non_empty(b.categories.as_ref()) {
        b.categories = fill.categories;
    }
    if !non_empty(b.language.as_ref()) {
        b.language = fill.language;
    }
    if b.is_abridged.is_none() {
        b.is_abridged = fill.is_abridged;
    }
    // A rating and its counts are one store's: never one's score beside
    // another's count.
    if b.rating_overall.is_none() {
        b.rating_overall = fill.rating_overall;
        b.rating_performance = fill.rating_performance;
        b.rating_story = fill.rating_story;
        b.rating_count = fill.rating_count;
        b.review_count = fill.review_count;
    }
    b
}

/// True for compact ISBN-10 (digits plus optional trailing X) or ISBN-13 digit strings.
pub(crate) fn isbn_like(raw: &str) -> bool {
    let compact: String = raw.chars().filter(|c| *c != '-').collect();
    let b = compact.as_bytes();
    match b.len() {
        13 => b.iter().all(|c| c.is_ascii_digit()),
        10 => {
            b[..9].iter().all(|c| c.is_ascii_digit())
                && (b[9].is_ascii_digit() || b[9].eq_ignore_ascii_case(&b'X'))
        }
        _ => false,
    }
}

/// One storefront catalog-detail lookup a title-meta fill can make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FillLookup {
    /// The store's own product id for an edition it listed
    /// (`detailByProductId`).
    Product(String),
    /// The title's ISBN (`detailByIsbn`).
    Isbn(String),
    /// The title's ASIN (`detailByAsin`); only `store_ratings_plan` makes
    /// it, since title-meta asks by ASIN before it fills.
    Asin(String),
}

impl FillLookup {
    /// What kind of lookup this is (`product`, `isbn` or `asin`), for logs
    /// that must not name the title.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Product(_) => "product",
            Self::Isbn(_) => "isbn",
            Self::Asin(_) => "asin",
        }
    }

    /// The id this lookup asks the store for (a product id, an ISBN or an
    /// ASIN).
    #[must_use]
    pub fn key(&self) -> &str {
        match self {
            Self::Product(id) | Self::Isbn(id) | Self::Asin(id) => id,
        }
    }

    /// Makes this lookup at `store`, in the marketplace `region` when it is
    /// by ASIN.
    ///
    /// # Errors
    ///
    /// Returns the store's error.
    pub(crate) async fn ask(
        &self,
        store: &dyn ContentSource,
        region: &str,
    ) -> bookclerk_source::Result<Option<CatalogHit>> {
        match self {
            Self::Product(id) => store.catalog_detail(id).await,
            Self::Isbn(isbn) => store.catalog_detail_by_isbn(isbn).await,
            Self::Asin(asin) => store.catalog_detail_by_asin(asin, region).await,
        }
    }
}

/// What a store declared about catalog-detail lookups, as a title-meta fill
/// plan reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FillStoreLookups {
    /// The store's plugin key; two lookups for the same key and id are one.
    pub plugin_key: String,
    /// The store declared `detailByProductId`.
    pub by_product_id: bool,
    /// The store declared `detailByIsbn`.
    pub by_isbn: bool,
}

/// Why a title-meta query was refused before any lookup ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleMetaQueryProblem {
    /// The query named more than [`TITLE_META_MAX_STORE_EDITIONS`] store
    /// editions.
    TooManyStoreEditions,
    /// The query's title, ASIN and ISBN are all blank.
    NothingToLookUp,
}

impl std::fmt::Display for TitleMetaQueryProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooManyStoreEditions => write!(
                f,
                "at most {TITLE_META_MAX_STORE_EDITIONS} store editions per title-meta query"
            ),
            Self::NothingToLookUp => f.write_str("title, asin, or isbn is required"),
        }
    }
}

/// Checks a title-meta query from a client before it is resolved.
///
/// # Errors
///
/// Returns [`TitleMetaQueryProblem::TooManyStoreEditions`] when the query
/// names more than [`TITLE_META_MAX_STORE_EDITIONS`] editions, and
/// [`TitleMetaQueryProblem::NothingToLookUp`] when its title, ASIN and ISBN
/// are all blank.
pub fn check_title_meta_query(
    query: &TitleMetaQuery,
) -> std::result::Result<(), TitleMetaQueryProblem> {
    if query.store_editions.len() > TITLE_META_MAX_STORE_EDITIONS {
        return Err(TitleMetaQueryProblem::TooManyStoreEditions);
    }
    let blank = |v: Option<&str>| v.unwrap_or("").trim().is_empty();
    if query.title.trim().is_empty() && blank(query.asin.as_deref()) && blank(query.isbn.as_deref())
    {
        return Err(TitleMetaQueryProblem::NothingToLookUp);
    }
    Ok(())
}

/// The ISBN the store fill looks a title up by: its ISBN, or an ASIN
/// shaped like one (Audible lists some print-matched titles that way).
pub(crate) fn fill_isbn(query: &TitleMetaQuery) -> Option<&str> {
    query
        .isbn
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            query
                .asin
                .as_deref()
                .map(str::trim)
                .filter(|s| isbn_like(s))
        })
}

/// A cover a title-meta answer found, and the stored store products it may
/// be kept on ([`plan_found_cover`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundCoverPlan {
    /// The found cover's URL, trimmed; always `https://`.
    pub cover_url: String,
    /// The `(plugin key, product id)` pairs the cover describes: those
    /// whose product id is an id of the record the cover came from.
    pub products: Vec<(String, String)>,
}

/// The `(plugin key, product id)` pairs a title-meta query's store editions
/// name, in edition order.
///
/// Source and product id are trimmed and an edition missing either is
/// skipped. Listings are stored under their storefront's plugin key, which
/// a plugin installed from a path does not share with its id, so
/// `plugin_key` maps a source id to its key; a source it does not know
/// keeps its id.
///
/// # Arguments
///
/// * `query` - The title-meta query, already checked.
/// * `plugin_key` - The plugin key of a deployed storefront, by source id.
///
/// # Returns
///
/// The products, one per usable edition.
pub fn title_meta_products(
    query: &TitleMetaQuery,
    plugin_key: impl Fn(&str) -> Option<String>,
) -> Vec<(String, String)> {
    query
        .store_editions
        .iter()
        .filter_map(|e| {
            let source = e.source.trim();
            let product = e.product_id.trim();
            if source.is_empty() || product.is_empty() {
                return None;
            }
            let key = plugin_key(source).unwrap_or_else(|| source.to_string());
            Some((key, product.to_string()))
        })
        .collect()
}

/// Decides where a cover a title-meta lookup found may be kept.
///
/// The query's products come from the client and the answer's ids and
/// cover from metadata providers, so a found cover is kept only when it is
/// an `https://` URL, and only on a product whose id (ignoring ASCII case
/// and surrounding space) is an id of the record the cover came from
/// ([`TitleMeta::cover_ids`]). A query cannot pin one title's cover on
/// another title's listing.
///
/// # Arguments
///
/// * `products` - The query's products ([`title_meta_products`]).
/// * `cover_url` - The cover the lookup found.
/// * `cover_ids` - The ids of the book the cover shows
///   ([`TitleMeta::cover_ids`]).
///
/// # Returns
///
/// The cover and the products it may be kept on, or `None` when it may be
/// kept nowhere.
pub fn plan_found_cover(
    products: &[(String, String)],
    cover_url: Option<&str>,
    cover_ids: &[&str],
) -> Option<FoundCoverPlan> {
    let cover = cover_url
        .map(str::trim)
        .filter(|c| c.starts_with("https://"))?;
    let own: Vec<String> = cover_ids
        .iter()
        .map(|id| id.trim().to_ascii_uppercase())
        .filter(|id| !id.is_empty())
        .collect();
    let described: Vec<(String, String)> = products
        .iter()
        .filter(|(_, product)| own.contains(&product.trim().to_ascii_uppercase()))
        .cloned()
        .collect();
    (!described.is_empty()).then(|| FoundCoverPlan {
        cover_url: cover.to_string(),
        products: described,
    })
}

/// Plans the catalog-detail lookups that can fill `query`, in the order to
/// try them.
///
/// Each listing store that declared `detailByProductId` comes first, by its
/// own product id (in the query's edition order, at most two), then each
/// store in `isbn_stores` that declared `detailByIsbn`, by the title's ISBN
/// (or an ISBN-shaped ASIN). A store already asked for the same id is
/// skipped, and the plan holds at most three lookups. Reads only declared
/// capabilities, so no guest is woken to plan.
///
/// # Arguments
///
/// * `query` - The title-meta query, already checked.
/// * `resolve` - Finds the store an edition names by its source id.
/// * `isbn_stores` - The stores that may be asked by ISBN, in order.
/// * `lookups` - What a store declared.
///
/// # Returns
///
/// The stores to ask, each with the lookup to make.
pub fn plan_title_meta_fill<S>(
    query: &TitleMetaQuery,
    resolve: impl Fn(&str) -> Option<S>,
    isbn_stores: impl IntoIterator<Item = S>,
    lookups: impl Fn(&S) -> FillStoreLookups,
) -> Vec<(S, FillLookup)> {
    plan_store_lookups(
        query,
        resolve,
        isbn_stores,
        lookups,
        STORE_FILL_MAX_PRODUCT_LOOKUPS,
        STORE_FILL_MAX_LOOKUPS,
    )
}

/// [`plan_title_meta_fill`] with the caps given: at most `max_products`
/// lookups by product id, and at most `max_lookups` in all.
fn plan_store_lookups<S>(
    query: &TitleMetaQuery,
    resolve: impl Fn(&str) -> Option<S>,
    isbn_stores: impl IntoIterator<Item = S>,
    lookups: impl Fn(&S) -> FillStoreLookups,
    max_products: usize,
    max_lookups: usize,
) -> Vec<(S, FillLookup)> {
    let mut plan: Vec<(S, FillLookup)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for edition in &query.store_editions {
        let product_id = edition.product_id.trim();
        if product_id.is_empty() {
            continue;
        }
        let Some(store) = resolve(edition.source.trim()) else {
            continue;
        };
        let declared = lookups(&store);
        if !declared.by_product_id || !seen.insert((declared.plugin_key, product_id.to_string())) {
            continue;
        }
        plan.push((store, FillLookup::Product(product_id.to_string())));
        if plan.len() == max_products {
            break;
        }
    }
    if let Some(isbn) = fill_isbn(query) {
        for store in isbn_stores {
            if plan.len() >= max_lookups {
                break;
            }
            let declared = lookups(&store);
            // A store whose product ids are ISBNs was just asked this one.
            if declared.by_isbn && seen.insert((declared.plugin_key, isbn.to_string())) {
                plan.push((store, FillLookup::Isbn(isbn.to_string())));
            }
        }
    }
    plan.truncate(max_lookups);
    plan
}

/// The title-meta fill plan over the registry's stores (see
/// [`plan_title_meta_fill`]).
fn store_fill_plan(
    query: &TitleMetaQuery,
    sources: &SourceRegistry,
) -> Vec<(Arc<dyn ContentSource>, FillLookup)> {
    plan_title_meta_fill(
        query,
        |id| sources.get(id),
        sources.routed(),
        declared_lookups,
    )
}

/// Plans one lookup for every store that answers by the title's ASIN, for
/// every listing of `query` and for every store that answers by its ISBN,
/// the last two in the order [`plan_title_meta_fill`] gives but without its
/// caps: each store has a rating of its own, so none stands in
/// for another. The query's edition limit
/// ([`TITLE_META_MAX_STORE_EDITIONS`]) and the stores deployed bound it.
pub(crate) fn store_ratings_plan(
    query: &TitleMetaQuery,
    sources: &SourceRegistry,
) -> Vec<(Arc<dyn ContentSource>, FillLookup)> {
    let mut plan = Vec::new();
    if let Some(asin) = query_asin(query) {
        plan.extend(
            asin_stores(sources)
                .into_iter()
                .map(|store| (store, FillLookup::Asin(asin.clone()))),
        );
    }
    let by_asin = plan.len();
    let listed = plan_store_lookups(
        query,
        |id| sources.get(id),
        sources.routed(),
        declared_lookups,
        usize::MAX,
        usize::MAX,
    );
    for (store, lookup) in listed {
        // A store whose product ids are ASINs is asked this one already.
        let asked = plan[..by_asin].iter().any(|(other, asin)| {
            other.plugin_key() == store.plugin_key()
                && asin.key().eq_ignore_ascii_case(lookup.key())
        });
        if !asked {
            plan.push((store, lookup));
        }
    }
    plan
}

/// The query's ASIN, trimmed and upper-case, unless it is an ISBN (library
/// rows sometimes store an ISBN-10 in the ASIN column).
pub(crate) fn query_asin(query: &TitleMetaQuery) -> Option<String> {
    query
        .asin
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !isbn_like(s))
        .map(str::to_ascii_uppercase)
}

/// The catalog-detail lookups `store` declared.
fn declared_lookups(store: &Arc<dyn ContentSource>) -> FillStoreLookups {
    FillStoreLookups {
        plugin_key: store.plugin_key().to_string(),
        by_product_id: store.answers_catalog_detail_by_product_id(),
        by_isbn: store.answers_catalog_detail_by_isbn(),
    }
}

/// Gap-fills a sparse result from the storefronts' catalog details, in the
/// order [`store_fill_plan`] gives; the first record found wins, a store
/// that fails is skipped, and the lookups together stop after
/// [`STORE_FILL_TIMEOUT`].
///
/// # Returns
///
/// The record found, and [`Settlement::Unsettled`] when a store failed
/// before the record (or before the plan ran out) or the fill timed out:
/// the failed store, asked first, might have had the record.
async fn fill_from_source_catalog(
    query: &TitleMetaQuery,
    sources: Option<&SourceRegistry>,
) -> (Option<TitleMeta>, Settlement) {
    let Some(sources) = sources else {
        return (None, Settlement::Settled);
    };
    let plan = store_fill_plan(query, sources);
    let planned: Vec<String> = plan
        .iter()
        .map(|(store, lookup)| format!("{}:{}", store.id(), lookup.kind()))
        .collect();
    // Which lookup of the plan was running when time ran out, so a timeout
    // names the slow store; the title itself is redacted from uploads.
    let step = std::sync::atomic::AtomicUsize::new(0);
    let filled = fill_in_order(plan, title_meta_region(query), &step);
    match tokio::time::timeout(STORE_FILL_TIMEOUT, filled).await {
        Ok(found) => found,
        Err(_) => {
            let at = step.load(std::sync::atomic::Ordering::Relaxed);
            tracing::debug!(
                title = %query.title,
                waiting_on = planned.get(at).map_or("", String::as_str),
                plan = %planned.join(","),
                "title-meta store fill timed out"
            );
            (None, Settlement::Unsettled)
        }
    }
}

/// Runs a fill plan in order and returns the first record found, settled
/// only when no store before it (or, with no record, no store at all)
/// failed.
async fn fill_in_order(
    plan: Vec<(Arc<dyn ContentSource>, FillLookup)>,
    region: &str,
    step: &std::sync::atomic::AtomicUsize,
) -> (Option<TitleMeta>, Settlement) {
    let mut settlement = Settlement::Settled;
    for (index, (store, lookup)) in plan.into_iter().enumerate() {
        step.store(index, std::sync::atomic::Ordering::Relaxed);
        match lookup.ask(store.as_ref(), region).await {
            Ok(Some(hit)) => return (Some(TitleMeta::from_catalog_hit(hit)), settlement),
            Ok(None) => {}
            Err(err) => {
                settlement = Settlement::Unsettled;
                tracing::debug!(
                    source = %store.id(),
                    key = lookup.key(),
                    error = %err,
                    "title-meta catalog_detail failed"
                );
            }
        }
    }
    (None, settlement)
}

/// Process-wide TTL cache of title-sample answers (6 hours, 512 entries):
/// the sample URL a store gave, or `None` when none had one.
fn title_sample_cache() -> &'static TtlCache<Option<String>> {
    static CACHE: OnceLock<TtlCache<Option<String>>> = OnceLock::new();
    CACHE.get_or_init(|| TtlCache::new(Duration::from_secs(6 * 60 * 60), 512))
}

/// Longest one store may take to list a page of reviews; a person opened
/// them and waits.
const REVIEWS_TIMEOUT: Duration = Duration::from_secs(10);

/// Longest a title-sample lookup spends on storefront calls. Longer than
/// [`STORE_FILL_TIMEOUT`]: a person pressed play and waits for this one
/// answer, and a store may try several marketplaces for a product id.
const SAMPLE_LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);

/// The public audio sample a storefront offers for a title, for the
/// "Play sample" control of a title's details.
///
/// Asks the same stores, in the same order, as the title-meta store fill
/// ([`plan_title_meta_fill`]): the listing stores that declared
/// `detailByProductId` by their own product ids, then the stores that
/// declared `detailByIsbn` by the title's ISBN. The first catalog record
/// with a `sample_url` wins; a store that fails is skipped, and the calls
/// together stop after ten seconds. A URL is cached for six hours only when
/// it is the first store's answer in that order, and is checked against
/// `usable` again on every hit; a miss is cached only when every store
/// answered and none offered a sample at all. A timeout, a failed store or
/// a URL `usable` refused leaves nothing cached (a later store's URL is
/// still returned), so callers with different rules never see each
/// other's choice.
///
/// # Arguments
///
/// * `query` - The title, as the details dialog sends title-meta.
/// * `sources` - Loaded storefronts.
/// * `usable` - Whether the caller can serve a sample URL (for the
///   daemon, one it can sign into a path); a record whose URL is not
///   usable is passed over for the next store's.
///
/// # Returns
///
/// The sample's URL as the store gave it; the caller signs it into a
/// same-origin path and never hands it to a client. `None` when no store
/// offered a usable one.
pub async fn resolve_title_sample(
    query: &TitleMetaQuery,
    sources: &SourceRegistry,
    usable: fn(&str) -> bool,
) -> Option<String> {
    let editions: Vec<String> = query
        .store_editions
        .iter()
        .map(|ed| format!("{}:{}", ed.source.trim(), ed.product_id.trim()))
        .collect();
    let editions = editions.join(",");
    let key = cache_key(&[
        "title-sample-v2",
        fill_isbn(query).unwrap_or(""),
        editions.as_str(),
    ]);
    match title_sample_cache().get(&key) {
        Some(Some(url)) if usable(url.trim()) => return Some(url),
        Some(None) => return None,
        // Not cached, or cached for a caller that accepted a URL this one
        // does not: ask the stores.
        Some(Some(_)) | None => {}
    }
    let plan = store_fill_plan(query, sources);
    let sample = sample_in_order(plan, title_meta_region(query), usable);
    let outcome = tokio::time::timeout(SAMPLE_LOOKUP_TIMEOUT, sample)
        .await
        .unwrap_or_else(|_| {
            tracing::debug!(title = %query.title, "title-sample lookup timed out");
            SampleOutcome::Unsettled
        });
    match outcome {
        SampleOutcome::Found(url) => {
            title_sample_cache().insert(key, Some(url.clone()));
            Some(url)
        }
        SampleOutcome::NoneOffered => {
            title_sample_cache().insert(key, None);
            None
        }
        // A later store's sample, after a failed store or one whose URL
        // this caller refused: served, but not cached, so the cache only
        // ever holds the first store's answer and every caller judges it
        // with its own rule.
        SampleOutcome::FoundLater(url) => Some(url),
        SampleOutcome::Unsettled => None,
    }
}

/// What a run of the fill plan learned about a title's sample.
#[derive(Debug, PartialEq, Eq)]
enum SampleOutcome {
    /// The first store's sample URL, every store before it having answered
    /// with no sample; cacheable for every caller.
    Found(String),
    /// A usable sample URL found after a store failed or offered a URL the
    /// caller refused; served to this caller but not cached.
    FoundLater(String),
    /// Every store answered and no record carried a sample URL.
    NoneOffered,
    /// No usable URL, but a store failed, the lookup timed out, or a record
    /// carried a URL the caller could not use; another try (or another
    /// caller) may find one, so this is not cached.
    Unsettled,
}

/// Runs a fill plan in order and returns the first `usable` sample URL a
/// record carries.
async fn sample_in_order(
    plan: Vec<(Arc<dyn ContentSource>, FillLookup)>,
    region: &str,
    usable: fn(&str) -> bool,
) -> SampleOutcome {
    let mut settled = true;
    for (store, lookup) in plan {
        match lookup.ask(store.as_ref(), region).await {
            Ok(Some(hit)) => match hit.sample_url {
                Some(url) if usable(url.trim()) => {
                    return if settled {
                        SampleOutcome::Found(url)
                    } else {
                        SampleOutcome::FoundLater(url)
                    };
                }
                Some(_) => settled = false,
                None => {}
            },
            Ok(None) => {}
            Err(err) => {
                settled = false;
                tracing::debug!(
                    source = %store.id(),
                    lookup = lookup.kind(),
                    error = %err,
                    "title-sample catalog_detail failed"
                );
            }
        }
    }
    if settled {
        SampleOutcome::NoneOffered
    } else {
        SampleOutcome::Unsettled
    }
}

/// Resolve public metadata for a title detail dialog.
///
/// When `sources` is provided, sparse provider results are gap-filled
/// from storefront [`bookclerk_source::ContentSource::catalog_detail`]: the
/// listing stores that declared `detailByProductId`, then the stores that
/// declared `detailByIsbn`.
///
/// # Arguments
///
/// * `query` - Query vector or free-text search string.
/// * `providers` - Deployed metadata providers asked for records.
/// * `sources` - String `sources` for this call.
///
/// # Returns
///
/// On success, the inner `Option<TitleMeta>` value (see
/// [`resolve_title_meta_answer`] for how long it is cached).
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn resolve_title_meta(
    query: &TitleMetaQuery,
    providers: Arc<dyn MetadataProviders>,
    sources: Option<&SourceRegistry>,
) -> Result<Option<TitleMeta>> {
    Ok(resolve_title_meta_answer(query, providers, sources)
        .await
        .meta)
}

/// Resolve public metadata for a title, saying whether the answer is final.
///
/// A settled answer (every provider and planned store answered) is cached
/// for six hours, a miss included. An unsettled one (a provider or store
/// failed or the store fill timed out) is still returned but cached only for
/// [`TITLE_META_RETRY_TTL`], so a transient failure is retried soon
/// instead of hiding the title's details for hours.
///
/// # Arguments
///
/// * `query` - The title to describe.
/// * `providers` - Deployed metadata providers asked for records.
/// * `sources` - The deployed storefronts, asked by ASIN and for
///   gap-filling from their catalogs.
///
/// # Returns
///
/// The metadata (or `None`) and its [`Settlement`].
pub async fn resolve_title_meta_answer(
    query: &TitleMetaQuery,
    providers: Arc<dyn MetadataProviders>,
    sources: Option<&SourceRegistry>,
) -> TitleMetaAnswer {
    let region = title_meta_region(query);
    let stores = sources.map(asin_stores).unwrap_or_default();
    let key = title_meta_key(query, providers.as_ref(), &stores);
    if let Some(meta) = title_meta_cache().get(&key) {
        return TitleMetaAnswer {
            meta,
            settlement: Settlement::Settled,
        };
    }
    if let Some(meta) = title_meta_retry_cache().get(&key) {
        return TitleMetaAnswer {
            meta,
            settlement: Settlement::Unsettled,
        };
    }

    let answer =
        resolve_title_meta_uncached(query, providers.as_ref(), region, sources, &stores).await;
    match answer.settlement {
        Settlement::Settled => title_meta_cache().insert(key, answer.meta.clone()),
        Settlement::Unsettled => title_meta_retry_cache().insert(key, answer.meta.clone()),
    }
    answer
}

/// The marketplace a title-meta query asks in (`us` when it names none).
pub(crate) fn title_meta_region(query: &TitleMetaQuery) -> &str {
    let region = query.region.trim();
    if region.is_empty() {
        "us"
    } else {
        region
    }
}

/// The title-meta caches' key for `query` asked of `providers` and the
/// `stores` that answer by ASIN.
///
/// Both are part of the key: deploying or removing one asks again instead
/// of serving what the old set answered.
fn title_meta_key(
    query: &TitleMetaQuery,
    providers: &dyn MetadataProviders,
    stores: &[Arc<dyn ContentSource>],
) -> String {
    let stores: Vec<&str> = stores.iter().map(|s| s.plugin_key()).collect();
    let provider_set = providers.provider_keys().join(",");
    let provider_set = provider_set.as_str();
    let editions: Vec<String> = query
        .store_editions
        .iter()
        .map(|ed| format!("{}:{}", ed.source.trim(), ed.product_id.trim()))
        .collect();
    let editions = editions.join(",");
    cache_key(&[
        "title-meta-v11",
        provider_set,
        &stores.join(","),
        title_meta_region(query),
        query.asin.as_deref().unwrap_or(""),
        query.isbn.as_deref().unwrap_or(""),
        query.title.as_str(),
        query.authors.as_deref().unwrap_or(""),
        editions.as_str(),
    ])
}

/// Adds what the stores that answer by ASIN say of `asin` to `meta`; the
/// first with a record wins, and together they have [`STORE_FILL_TIMEOUT`].
///
/// # Returns
///
/// The metadata with the record in it, and [`Settlement::Unsettled`] when a
/// store failed before it or time ran out.
async fn add_asin_detail(
    meta: Option<TitleMeta>,
    asin: &str,
    region: &str,
    stores: &[Arc<dyn ContentSource>],
) -> (Option<TitleMeta>, Settlement) {
    let plan = stores
        .iter()
        .map(|store| (Arc::clone(store), FillLookup::Asin(asin.to_owned())))
        .collect();
    let step = std::sync::atomic::AtomicUsize::new(0);
    let asked = fill_in_order(plan, region, &step);
    let (detail, settlement) = tokio::time::timeout(STORE_FILL_TIMEOUT, asked)
        .await
        .unwrap_or_else(|_| {
            tracing::debug!(asin = %asin, "title-meta lookup by ASIN timed out");
            (None, Settlement::Unsettled)
        });
    let meta = match (meta, detail) {
        (Some(meta), Some(detail)) => Some(meta.with_asin_detail(detail)),
        (meta, detail) => meta.or(detail),
    };
    (meta, settlement)
}

/// The ASIN of `meta` that is still to be asked about: not an ISBN, and not
/// `asked`.
fn unasked_asin(meta: Option<&TitleMeta>, asked: Option<&str>) -> Option<String> {
    meta?
        .asin
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !isbn_like(s))
        .map(str::to_ascii_uppercase)
        .filter(|asin| asked != Some(asin.as_str()))
}

/// Resolves title metadata without the TTL cache (provider record by ASIN,
/// then storefront fill), noting every failed step in the settlement.
/// `stores` are the ones of `sources` that answer by ASIN.
async fn resolve_title_meta_uncached(
    query: &TitleMetaQuery,
    providers: &dyn MetadataProviders,
    region: &str,
    sources: Option<&SourceRegistry>,
    stores: &[Arc<dyn ContentSource>],
) -> TitleMetaAnswer {
    let mut settlement = Settlement::Settled;
    // Prefer a single provider lookup by ASIN. Matching by title and author
    // takes several round-trips and is easy to stack under the API budget
    // when many detail modals open — only fall back when no ASIN is known.
    let mut asked = query_asin(query);
    let mut meta = None;
    if let Some(asin) = asked.as_deref() {
        let (found, coverage) = enrichment_for_asin_checked(providers, asin, region).await;
        settlement = settlement.and(coverage.into());
        let found = found.map(TitleMeta::from_enrichment);
        let (found, settled) = add_asin_detail(found, asin, region, stores).await;
        settlement = settlement.and(settled);
        meta = found;
    }

    if meta.is_none() {
        let title = query.title.trim();
        let authors = query
            .authors
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let isbn = fill_isbn(query);
        if !title.is_empty() || isbn.is_some() {
            let mq = MatchQuery {
                title: if title.is_empty() {
                    isbn.unwrap_or("")
                } else {
                    title
                },
                subtitle: None,
                author: authors,
                narrator: query
                    .narrators
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
                isbn,
                duration_minutes: query.length_minutes.map(|n| n as f64),
            };
            let min = f64::from(DEFAULT_ENRICH_MIN_CONFIDENCE) / 100.0;
            let (scored, coverage) = lookup_by_metadata(stores, providers, &mq, region, min).await;
            settlement = settlement.and(coverage.into());
            meta = scored.map(|scored| TitleMeta::from_enrichment(scored.enrichment));
        }
    }

    if let Some(asin) = unasked_asin(meta.as_ref(), asked.as_deref()) {
        let (found, settled) = add_asin_detail(meta, &asin, region, stores).await;
        settlement = settlement.and(settled);
        meta = found;
        asked = Some(asin);
    }

    if title_meta_needs_store_fill(meta.as_ref()) {
        let (fill, filled) = fill_from_source_catalog(query, sources).await;
        settlement = settlement.and(filled);
        if let Some(fill) = fill {
            meta = Some(merge_title_meta(meta, fill));
        }
    }

    // A listing the fill found may be the first to name the ASIN.
    if let Some(asin) = unasked_asin(meta.as_ref(), asked.as_deref()) {
        let (found, settled) = add_asin_detail(meta, &asin, region, stores).await;
        settlement = settlement.and(settled);
        meta = found;
    }

    if let Some(meta) = &mut meta {
        meta.normalize();
    }
    TitleMetaAnswer { meta, settlement }
}

/// The wire name of a review order.
fn review_sort_name(sort: CustomerReviewSort) -> &'static str {
    match sort {
        CustomerReviewSort::MostHelpful => "MostHelpful",
        CustomerReviewSort::MostRecent => "MostRecent",
    }
}

/// The review order a request names: `MostRecent` (or `recent`), any other
/// text the most helpful first.
fn review_sort(raw: &str) -> CustomerReviewSort {
    let raw = raw.trim();
    if raw.eq_ignore_ascii_case("MostRecent") || raw.eq_ignore_ascii_case("recent") {
        CustomerReviewSort::MostRecent
    } else {
        CustomerReviewSort::MostHelpful
    }
}

/// Resolve one page of customer reviews for infinite scroll.
///
/// Asks the stores that answer by ASIN and list what their customers wrote
/// (`customerReviews`), in plugin order; the first with reviews wins.
///
/// # Arguments
///
/// * `query` - The title's ASIN, the page and the order.
/// * `sources` - The deployed storefronts.
///
/// # Returns
///
/// The page, empty when no store has reviews or a store failed; only an
/// answer every asked store gave is cached.
pub async fn resolve_title_reviews(
    query: &TitleReviewsQuery,
    sources: &SourceRegistry,
) -> TitleReviewsPage {
    let asin = query.asin.trim().to_ascii_uppercase();
    let region = query.region.trim();
    let region = if region.is_empty() { "us" } else { region };
    let sort = review_sort(&query.sort_by);
    let mut out = TitleReviewsPage {
        asin,
        page: query.page.max(1),
        page_size: query.page_size.clamp(1, 20),
        has_more: false,
        sort_by: review_sort_name(sort).to_string(),
        reviews: Vec::new(),
    };
    let mut stores = asin_stores(sources);
    stores.retain(|store| store.answers_customer_reviews());
    if out.asin.is_empty() || stores.is_empty() {
        return out;
    }

    let keys: Vec<&str> = stores.iter().map(|s| s.plugin_key()).collect();
    let key = cache_key(&[
        "title-reviews-v4",
        &keys.join(","),
        region,
        &out.asin,
        &out.sort_by,
        &out.page.to_string(),
        &out.page_size.to_string(),
    ]);
    if let Some(cached) = title_reviews_cache().get(&key) {
        return cached;
    }

    let params = ListReviewsParams {
        product_id: out.asin.clone(),
        asin: Some(out.asin.clone()),
        region: region.to_string(),
        page: out.page,
        limit: out.page_size,
        sort,
    };
    let mut settled = true;
    for store in &stores {
        let asked = tokio::time::timeout(REVIEWS_TIMEOUT, store.customer_reviews(&params)).await;
        match asked {
            Ok(Ok(found)) if !found.reviews.is_empty() => {
                out.has_more = found.next_page.is_some();
                out.reviews = found.reviews.into_iter().map(TitleReview::from).collect();
                break;
            }
            Ok(Ok(_)) => {}
            Ok(Err(err)) => {
                settled = false;
                tracing::debug!(
                    source = %store.id(),
                    asin = %out.asin,
                    error = %err,
                    "title-reviews lookup failed"
                );
            }
            Err(_) => {
                settled = false;
                tracing::debug!(source = %store.id(), asin = %out.asin, "title-reviews lookup timed out");
            }
        }
    }
    if settled {
        title_reviews_cache().insert(key, out.clone());
    }
    out
}

/// Longest a title-meta batch waits before answering with what resolved.
///
/// A query still working then answers as failed (the route shows no
/// metadata for it, and the browser asks again later), and keeps running in
/// the background so its answer is cached for that next ask (briefly, when
/// it ends unsettled; see [`Settlement`]).
pub const TITLE_META_BATCH_DEADLINE: Duration = Duration::from_secs(6);

/// Resolve many title-meta queries with bounded concurrency (order preserved).
///
/// At most `max_concurrent` queries run at once, and each finished query
/// frees its slot for the next one at once (no query waits for the slowest
/// of a group). The batch answers within [`TITLE_META_BATCH_DEADLINE`].
///
/// # Arguments
///
/// * `queries` - Batch of title-meta queries.
/// * `max_concurrent` - Most queries resolving at once (clamped to 1..=8).
/// * `providers` - Deployed metadata providers asked for records.
/// * `sources` - The deployed storefronts, for gap-filling from their
///   catalogs.
///
/// # Returns
///
/// One answer per query, in order, each with its [`Settlement`]. A query
/// that failed, was cancelled or did not finish by the deadline is an
/// error.
pub async fn resolve_title_meta_batch(
    queries: &[TitleMetaQuery],
    max_concurrent: usize,
    providers: Arc<dyn MetadataProviders>,
    sources: Option<&SourceRegistry>,
) -> Vec<Result<TitleMetaAnswer>> {
    let deadline = tokio::time::Instant::now() + TITLE_META_BATCH_DEADLINE;
    let slots = Arc::new(tokio::sync::Semaphore::new(max_concurrent.clamp(1, 8)));
    let sources = sources.cloned();
    let mut set = tokio::task::JoinSet::new();
    for (index, q) in queries.iter().enumerate() {
        let q = q.clone();
        let sources = sources.clone();
        let providers = Arc::clone(&providers);
        let slots = Arc::clone(&slots);
        set.spawn_traced(async move {
            // The semaphore is never closed, so a slot always comes.
            let _slot = slots.acquire_owned().await.ok();
            (
                index,
                Ok(resolve_title_meta_answer(&q, providers, sources.as_ref()).await),
            )
        });
    }
    let mut slot: Vec<Option<Result<TitleMetaAnswer>>> = (0..queries.len()).map(|_| None).collect();
    let collect = async {
        while let Some(joined) = set.join_next().await {
            match joined {
                Ok((index, result)) => slot[index] = Some(result),
                Err(err) => tracing::debug!(error = %err, "title-meta batch task failed"),
            }
        }
    };
    if tokio::time::timeout_at(deadline, collect).await.is_err() {
        let late = set.len();
        // The late queries finish on their own and fill the caches.
        set.detach_all();
        tracing::debug!(
            queries = queries.len(),
            late,
            "title-meta batch answered at its deadline"
        );
    }
    slot.into_iter()
        .map(|result| {
            result.unwrap_or_else(|| {
                Err(crate::error::DiscoverError::message(
                    "title-meta query did not finish before the batch deadline",
                ))
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog_search::tests::DetailStore;

    /// A one-record answer with the given ids and cover.
    fn record(asin: Option<&str>, isbn: Option<&str>, cover: Option<&str>) -> TitleMeta {
        let mut meta = TitleMeta::from_catalog_hit(CatalogHit {
            title: "Snow Crash".into(),
            cover_url: cover.map(str::to_string),
            ..CatalogHit::default()
        });
        meta.asin = asin.map(str::to_string);
        meta.isbn = isbn.map(str::to_string);
        meta
    }

    #[test]
    fn a_merged_cover_keeps_the_ids_of_the_record_it_came_from() {
        // One record: its own ids name its cover.
        let one = record(Some("B0COVER001"), None, Some("https://c/a.jpg"));
        assert_eq!(one.cover_ids(), vec!["B0COVER001"]);
        // A store record fills an ISBN for another book: the cover stays
        // tied to the ASIN it came with.
        let merged = merge_title_meta(
            Some(one),
            record(None, Some("9780000000001"), Some("https://c/b.jpg")),
        );
        assert_eq!(merged.isbn.as_deref(), Some("9780000000001"));
        assert_eq!(merged.cover_url.as_deref(), Some("https://c/a.jpg"));
        assert_eq!(merged.cover_ids(), vec!["B0COVER001"]);
        let products = vec![("libro".to_string(), "9780000000001".to_string())];
        assert_eq!(
            plan_found_cover(&products, merged.cover_url.as_deref(), &merged.cover_ids()),
            None
        );
        // A cover the fill supplies carries the fill's ids, not the base's.
        let filled = merge_title_meta(
            Some(record(Some("B0BASE0001"), None, None)),
            record(None, Some("9780000000002"), Some("https://c/c.jpg")),
        );
        assert_eq!(filled.cover_ids(), vec!["9780000000002"]);
    }

    /// A detail store with the given declarations, its canned record, and
    /// its call log.
    fn store(
        id: &'static str,
        by_isbn: bool,
        by_product_id: bool,
        description: &str,
    ) -> (Arc<dyn ContentSource>, Arc<std::sync::Mutex<Vec<String>>>) {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let store = DetailStore {
            id,
            by_isbn,
            by_product_id,
            by_asin: false,
            answer: Some(CatalogHit {
                product_id: format!("{id}-1"),
                title: "Mistborn".into(),
                description: Some(description.into()),
                ..CatalogHit::default()
            }),
            fails: false,
            hangs: false,
            calls: calls.clone(),
            listed: Vec::new(),
        };
        (Arc::new(store), calls)
    }

    /// Providers whose lookup of `B0SLOW0001` never answers in time and
    /// that answer everything else at once with nothing.
    struct SlowAsin;

    #[async_trait::async_trait]
    impl MetadataProviders for SlowAsin {
        fn provider_keys(&self) -> Vec<String> {
            vec![String::from("test-provider")]
        }

        async fn lookup(
            &self,
            params: &bookclerk_plugin_sdk::MetadataLookupParams,
        ) -> bookclerk_enrich::MetadataAnswer {
            if params.identifiers.iter().any(|id| id.value == "B0SLOW0001") {
                tokio::time::sleep(Duration::from_secs(600)).await;
            }
            bookclerk_enrich::MetadataAnswer::default()
        }

        async fn search(
            &self,
            _params: &bookclerk_plugin_sdk::MetadataSearchParams,
        ) -> bookclerk_enrich::MetadataAnswer {
            bookclerk_enrich::MetadataAnswer::default()
        }

        async fn chapters(
            &self,
            _params: &bookclerk_plugin_sdk::MetadataChaptersParams,
        ) -> bookclerk_enrich::ChaptersAnswer {
            bookclerk_enrich::ChaptersAnswer::default()
        }
    }

    /// A batch answers at its deadline: the query still waiting on a slow
    /// provider is an error (not a cached "no metadata"), and the quick one
    /// keeps its answer.
    #[tokio::test(start_paused = true)]
    async fn a_batch_answers_at_its_deadline() {
        let mut slow = query(&[], None);
        slow.title = "Deadline Slow".into();
        slow.asin = Some("B0SLOW0001".into());
        let mut quick = query(&[], None);
        // An ASIN-shaped title is looked up at the providers directly, so
        // the quick query makes no catalog search over the network.
        quick.title = "B0QUICK001".into();
        let started = tokio::time::Instant::now();
        let results = resolve_title_meta_batch(&[slow, quick], 4, Arc::new(SlowAsin), None).await;
        assert!(started.elapsed() <= TITLE_META_BATCH_DEADLINE + Duration::from_millis(50));
        assert!(results[0].is_err(), "the slow query timed out");
        assert!(
            matches!(
                results[1],
                Ok(TitleMetaAnswer {
                    meta: None,
                    settlement: Settlement::Settled
                })
            ),
            "the quick query answered: {:?}",
            results[1]
        );
    }

    /// Providers that answer nothing and count their lookups.
    struct CountingLookups(std::sync::atomic::AtomicUsize);

    #[async_trait::async_trait]
    impl MetadataProviders for CountingLookups {
        fn provider_keys(&self) -> Vec<String> {
            vec![String::from("counting")]
        }

        async fn lookup(
            &self,
            _params: &bookclerk_plugin_sdk::MetadataLookupParams,
        ) -> bookclerk_enrich::MetadataAnswer {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            bookclerk_enrich::MetadataAnswer::default()
        }

        async fn search(
            &self,
            _params: &bookclerk_plugin_sdk::MetadataSearchParams,
        ) -> bookclerk_enrich::MetadataAnswer {
            bookclerk_enrich::MetadataAnswer::default()
        }

        async fn chapters(
            &self,
            _params: &bookclerk_plugin_sdk::MetadataChaptersParams,
        ) -> bookclerk_enrich::ChaptersAnswer {
            bookclerk_enrich::ChaptersAnswer::default()
        }
    }

    /// A miss cached while no provider was deployed does not hide the
    /// title from a provider deployed later; the new set's answer is
    /// cached under its own key.
    #[tokio::test]
    async fn a_new_provider_set_is_asked_past_the_old_sets_miss() {
        let mut asked = query(&[], None);
        // An ASIN-shaped title is looked up at the providers directly, so
        // no catalog search goes over the network.
        asked.title = "B0KEYSET01".into();
        let none = resolve_title_meta(
            &asked,
            Arc::new(bookclerk_enrich::NoMetadataProviders),
            None,
        )
        .await
        .unwrap();
        assert!(none.is_none());
        let counting = Arc::new(CountingLookups(std::sync::atomic::AtomicUsize::new(0)));
        for _ in 0..2 {
            resolve_title_meta(&asked, counting.clone(), None)
                .await
                .unwrap();
        }
        assert_eq!(
            counting.0.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "asked once past the old miss, then served from the cache"
        );
    }

    /// A query for "Mistborn" naming `editions` and carrying `isbn`.
    fn query(editions: &[(&str, &str)], isbn: Option<&str>) -> TitleMetaQuery {
        TitleMetaQuery {
            title: "Mistborn".into(),
            authors: None,
            asin: None,
            isbn: isbn.map(str::to_string),
            narrators: None,
            length_minutes: None,
            region: "us".into(),
            store_editions: editions
                .iter()
                .map(|(source, pid)| StoreEdition::new(*source, *pid))
                .collect(),
        }
    }

    /// The listing store answers by its own product id before any ISBN
    /// store is asked, whichever plugin id it has.
    #[tokio::test]
    async fn the_listing_store_fills_by_its_own_product_id_first() {
        let (listing, listing_calls) = store("graphicaudio", false, true, "From GA.");
        let (isbn_store, isbn_calls) = store("libro", true, false, "From Libro.");
        let mut registry = SourceRegistry::new();
        registry.register(listing);
        registry.register(isbn_store);

        let meta = fill_from_source_catalog(
            &query(&[("graphicaudio", "1716")], Some("9780000000001")),
            Some(&registry),
        )
        .await
        .0
        .expect("filled");
        assert_eq!(meta.description.as_deref(), Some("From GA."));
        assert_eq!(*listing_calls.lock().unwrap(), vec!["product:1716"]);
        assert!(isbn_calls.lock().unwrap().is_empty());
    }

    /// A listing store that declared no product lookup is never asked; the
    /// ISBN store answers instead.
    #[tokio::test]
    async fn an_undeclared_listing_store_is_skipped_for_the_isbn_store() {
        let (chirp, chirp_calls) = store("chirp", false, false, "From Chirp.");
        let (isbn_store, isbn_calls) = store("libro", true, false, "From Libro.");
        let mut registry = SourceRegistry::new();
        registry.register(chirp);
        registry.register(isbn_store);

        let meta = fill_from_source_catalog(
            &query(&[("chirp", "c-1")], Some("9780000000001")),
            Some(&registry),
        )
        .await
        .0
        .expect("filled");
        assert_eq!(meta.description.as_deref(), Some("From Libro."));
        assert!(chirp_calls.lock().unwrap().is_empty());
        assert_eq!(*isbn_calls.lock().unwrap(), vec!["isbn:9780000000001"]);

        // Without an ISBN or a declared listing store nothing is asked.
        assert!(matches!(
            fill_from_source_catalog(&query(&[("chirp", "c-1")], None), Some(&registry)).await,
            (None, Settlement::Settled)
        ));
        assert_eq!(isbn_calls.lock().unwrap().len(), 1);
    }

    /// The first record in fill order that carries a sample wins: a
    /// listing store's record without one falls through to the ISBN store,
    /// and the answer is cached so a second press asks no store again.
    #[tokio::test]
    async fn the_title_sample_comes_from_the_first_record_with_one() {
        let (listing, listing_calls) = store("graphicaudio", false, true, "From GA.");
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let with_sample: Arc<dyn ContentSource> = Arc::new(DetailStore {
            id: "libro",
            by_isbn: true,
            by_product_id: false,
            by_asin: false,
            answer: Some(CatalogHit {
                product_id: "libro-1".into(),
                title: "Mistborn".into(),
                sample_url: Some("https://samples.example/mistborn.mp3".into()),
                ..CatalogHit::default()
            }),
            fails: false,
            hangs: false,
            calls: calls.clone(),
            listed: Vec::new(),
        });
        let mut registry = SourceRegistry::new();
        registry.register(listing);
        registry.register(with_sample);

        let query = query(&[("graphicaudio", "sample-1")], Some("9780000005551"));
        let found = resolve_title_sample(&query, &registry, https).await;
        assert_eq!(
            found.as_deref(),
            Some("https://samples.example/mistborn.mp3")
        );
        assert_eq!(*listing_calls.lock().unwrap(), vec!["product:sample-1"]);
        assert_eq!(*calls.lock().unwrap(), vec!["isbn:9780000005551"]);

        assert_eq!(
            resolve_title_sample(&query, &registry, https)
                .await
                .as_deref(),
            Some("https://samples.example/mistborn.mp3")
        );
        assert_eq!(calls.lock().unwrap().len(), 1, "answered from the cache");

        // No store with a sample: none.
        let (only_listing, _) = store("graphicaudio", false, true, "From GA.");
        let mut bare = SourceRegistry::new();
        bare.register(only_listing);
        let miss = query_for_miss();
        assert!(resolve_title_sample(&miss, &bare, https).await.is_none());
    }

    /// A record whose sample the caller cannot serve is passed over for
    /// the next store's.
    #[tokio::test]
    async fn an_unusable_sample_url_falls_through() {
        let detail = |id: &'static str, url: &str| -> Arc<dyn ContentSource> {
            Arc::new(DetailStore {
                id,
                by_isbn: true,
                by_product_id: false,
                by_asin: false,
                answer: Some(CatalogHit {
                    product_id: format!("{id}-1"),
                    title: "Elantris".into(),
                    sample_url: Some(url.into()),
                    ..CatalogHit::default()
                }),
                fails: false,
                hangs: false,
                calls: Arc::new(std::sync::Mutex::new(Vec::new())),
                listed: Vec::new(),
            })
        };
        let mut registry = SourceRegistry::new();
        registry.register(detail("chirp", "http://samples.example/plain.mp3"));
        registry.register(detail("libro", "https://samples.example/elantris.mp3"));
        // The ISBN comes from an ISBN-shaped ASIN, as the fill reads it.
        let mut query = query(&[], None);
        query.asin = Some("9780000005568".into());
        let found = resolve_title_sample(&query, &registry, https).await;
        assert_eq!(
            found.as_deref(),
            Some("https://samples.example/elantris.mp3")
        );
    }

    /// A sample found past a URL one caller refused is not cached, so a
    /// caller that accepts the first store's URL still gets that one.
    #[tokio::test]
    async fn a_sample_found_past_a_refused_url_is_not_cached() {
        fn not_chirp(url: &str) -> bool {
            !url.contains("chirp")
        }
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let store = |id: &'static str, url: &str| -> Arc<dyn ContentSource> {
            Arc::new(DetailStore {
                id,
                by_isbn: true,
                by_product_id: false,
                by_asin: false,
                answer: Some(CatalogHit {
                    product_id: format!("{id}-1"),
                    title: "Mistborn".into(),
                    sample_url: Some(url.into()),
                    ..CatalogHit::default()
                }),
                fails: false,
                hangs: false,
                calls: calls.clone(),
                listed: Vec::new(),
            })
        };
        let mut registry = SourceRegistry::new();
        registry.register(store("chirp", "https://samples.example/chirp.mp3"));
        registry.register(store("libro", "https://samples.example/libro.mp3"));
        let asked = query(&[], Some("9780000005599"));
        assert_eq!(
            resolve_title_sample(&asked, &registry, not_chirp)
                .await
                .as_deref(),
            Some("https://samples.example/libro.mp3")
        );
        assert_eq!(
            resolve_title_sample(&asked, &registry, https)
                .await
                .as_deref(),
            Some("https://samples.example/chirp.mp3"),
            "the first store's sample, not the other caller's choice"
        );
    }

    /// A cached URL is checked against each caller's rule, and a failed
    /// store is asked again next time rather than cached as a miss.
    #[tokio::test]
    async fn the_sample_cache_keeps_each_callers_rule_and_retries_failures() {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut registry = SourceRegistry::new();
        registry.register(Arc::new(DetailStore {
            id: "libro",
            by_isbn: true,
            by_product_id: false,
            by_asin: false,
            answer: Some(CatalogHit {
                product_id: "libro-2".into(),
                title: "Warbreaker".into(),
                sample_url: Some("https://samples.example/warbreaker.mp3".into()),
                ..CatalogHit::default()
            }),
            fails: false,
            hangs: false,
            calls: calls.clone(),
            listed: Vec::new(),
        }));
        let asked = query(&[], Some("9780000005575"));
        assert!(resolve_title_sample(&asked, &registry, https)
            .await
            .is_some());
        // A caller that refuses the cached URL is not handed it; the store
        // is asked again and its refused answer is not cached as a miss.
        assert!(resolve_title_sample(&asked, &registry, never)
            .await
            .is_none());
        assert_eq!(calls.lock().unwrap().len(), 2);
        assert!(resolve_title_sample(&asked, &registry, https)
            .await
            .is_some());
        assert_eq!(
            calls.lock().unwrap().len(),
            2,
            "the found URL stayed cached"
        );

        let failed_calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut failing = SourceRegistry::new();
        failing.register(Arc::new(DetailStore {
            id: "libro",
            by_isbn: true,
            by_product_id: false,
            by_asin: false,
            answer: None,
            fails: true,
            hangs: false,
            calls: failed_calls.clone(),
            listed: Vec::new(),
        }));
        let down = query(&[], Some("9780000005582"));
        assert!(resolve_title_sample(&down, &failing, https).await.is_none());
        assert!(resolve_title_sample(&down, &failing, https).await.is_none());
        assert_eq!(
            failed_calls.lock().unwrap().len(),
            2,
            "a failure is not cached"
        );
    }

    /// A rule that accepts no sample URL.
    /// A detail store whose every lookup fails, with its call log.
    fn failing_store(
        id: &'static str,
        by_isbn: bool,
        by_product_id: bool,
    ) -> (Arc<dyn ContentSource>, Arc<std::sync::Mutex<Vec<String>>>) {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let store = DetailStore {
            id,
            by_isbn,
            by_product_id,
            by_asin: false,
            answer: None,
            fails: true,
            hangs: false,
            calls: calls.clone(),
            listed: Vec::new(),
        };
        (Arc::new(store), calls)
    }

    /// A fill is settled only when no store before the record (or, with
    /// no record, no store at all) failed: a failed first store might have
    /// had the record a later store stood in for.
    #[tokio::test]
    async fn a_fill_past_a_failed_store_is_unsettled() {
        let isbn = Some("9780000000002");
        let editions = [("graphicaudio", "1716")];

        let (down, _) = failing_store("graphicaudio", false, true);
        let (libro, _) = store("libro", true, false, "From Libro.");
        let mut registry = SourceRegistry::new();
        registry.register(down);
        registry.register(libro);
        let (meta, settlement) =
            fill_from_source_catalog(&query(&editions, isbn), Some(&registry)).await;
        assert_eq!(
            meta.and_then(|m| m.description).as_deref(),
            Some("From Libro.")
        );
        assert_eq!(settlement, Settlement::Unsettled);

        let (ga, _) = store("graphicaudio", false, true, "From GA.");
        let (down, _) = failing_store("libro", true, false);
        let mut registry = SourceRegistry::new();
        registry.register(ga);
        registry.register(down);
        let (meta, settlement) =
            fill_from_source_catalog(&query(&editions, isbn), Some(&registry)).await;
        assert!(meta.is_some(), "the first store answered");
        assert_eq!(
            settlement,
            Settlement::Settled,
            "the later store was never asked"
        );

        let (down, _) = failing_store("libro", true, false);
        let mut registry = SourceRegistry::new();
        registry.register(down);
        let (meta, settlement) = fill_from_source_catalog(&query(&[], isbn), Some(&registry)).await;
        assert!(meta.is_none());
        assert_eq!(settlement, Settlement::Unsettled);

        // No sources at all: nothing to ask, nothing to retry.
        assert!(matches!(
            fill_from_source_catalog(&query(&[], isbn), None).await,
            (None, Settlement::Settled)
        ));
    }

    /// A query whose ASIN-shaped title is looked up at the providers
    /// directly (no catalog search over the network), filled by ISBN.
    fn offline_query(title: &str, isbn: &str) -> TitleMetaQuery {
        let mut asked = query(&[], Some(isbn));
        asked.title = title.into();
        asked
    }

    /// A miss after a failed store is answered unsettled and kept only in
    /// the short retry cache, so the six-hour cache never holds it; a miss
    /// every store answered is settled and cached for six hours.
    #[tokio::test]
    async fn a_failed_store_fill_is_retried_not_remembered() {
        let providers: Arc<dyn MetadataProviders> = Arc::new(bookclerk_enrich::NoMetadataProviders);
        let (down, down_calls) = failing_store("libro", true, false);
        let mut failing = SourceRegistry::new();
        failing.register(down);
        let asked = offline_query("B0RETRY001", "9780000000019");

        let answer =
            resolve_title_meta_answer(&asked, Arc::clone(&providers), Some(&failing)).await;
        assert!(answer.meta.is_none());
        assert_eq!(answer.settlement, Settlement::Unsettled);
        assert_eq!(down_calls.lock().unwrap().len(), 1);
        let key = title_meta_key(&asked, providers.as_ref(), &[]);
        assert!(
            title_meta_cache().get(&key).is_none(),
            "not cached for hours"
        );
        assert!(title_meta_retry_cache().get(&key).is_some(), "held briefly");

        // Within the retry window the store is not asked again, and the
        // answer still says it is unsettled.
        let again = resolve_title_meta_answer(&asked, Arc::clone(&providers), Some(&failing)).await;
        assert_eq!(again.settlement, Settlement::Unsettled);
        assert_eq!(down_calls.lock().unwrap().len(), 1);

        // A store that answers "not found" settles the miss.
        let (empty, empty_calls) = {
            let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
            let store: Arc<dyn ContentSource> = Arc::new(DetailStore {
                id: "libro",
                by_isbn: true,
                by_product_id: false,
                by_asin: false,
                answer: None,
                fails: false,
                hangs: false,
                calls: calls.clone(),
                listed: Vec::new(),
            });
            (store, calls)
        };
        let mut answering = SourceRegistry::new();
        answering.register(empty);
        let settled = offline_query("B0RETRY002", "9780000000026");
        let answer =
            resolve_title_meta_answer(&settled, Arc::clone(&providers), Some(&answering)).await;
        assert!(answer.meta.is_none());
        assert_eq!(answer.settlement, Settlement::Settled);
        assert!(title_meta_cache()
            .get(&title_meta_key(&settled, providers.as_ref(), &[]))
            .is_some());
        let again = resolve_title_meta_answer(&settled, providers, Some(&answering)).await;
        assert_eq!(again.settlement, Settlement::Settled);
        assert_eq!(
            empty_calls.lock().unwrap().len(),
            1,
            "answered from the cache"
        );
    }

    /// A batch flags an unsettled answer so the client does not keep it.
    #[tokio::test]
    async fn a_batch_carries_each_answers_settlement() {
        let (down, _) = failing_store("libro", true, false);
        let mut failing = SourceRegistry::new();
        failing.register(down);
        let results = resolve_title_meta_batch(
            &[offline_query("B0RETRY003", "9780000000033")],
            4,
            Arc::new(bookclerk_enrich::NoMetadataProviders),
            Some(&failing),
        )
        .await;
        assert!(matches!(
            results[0],
            Ok(TitleMetaAnswer {
                meta: None,
                settlement: Settlement::Unsettled
            })
        ));
    }

    fn never(_url: &str) -> bool {
        false
    }

    /// The test callers' rule for a usable sample URL: `https` only.
    fn https(url: &str) -> bool {
        url.starts_with("https://")
    }

    /// A query no store offers a sample for.
    fn query_for_miss() -> TitleMetaQuery {
        query(&[("graphicaudio", "sample-miss")], None)
    }

    /// Many editions, repeats and unknown stores still make at most
    /// [`STORE_FILL_MAX_LOOKUPS`] lookups.
    #[test]
    fn the_fill_plan_is_deduplicated_and_capped() {
        let (listing, _) = store("graphicaudio", false, true, "From GA.");
        let mut registry = SourceRegistry::new();
        registry.register(listing);
        let editions = [
            ("graphicaudio", "1"),
            ("graphicaudio", " 1 "),
            ("unknown", "x"),
            ("graphicaudio", ""),
            ("graphicaudio", "2"),
            ("graphicaudio", "3"),
            ("graphicaudio", "4"),
        ];
        let plan = store_fill_plan(&query(&editions, None), &registry);
        assert_eq!(plan_ids(&plan), vec!["1", "2"]);
    }

    /// The lookups a plan makes, as `<store>:<product>` or `<store>:isbn:<v>`.
    fn plan_ids(plan: &[(Arc<dyn ContentSource>, FillLookup)]) -> Vec<String> {
        plan.iter()
            .map(|(store, lookup)| match lookup {
                FillLookup::Product(pid) if store.id() == "graphicaudio" => pid.clone(),
                FillLookup::Product(pid) => format!("{}:{pid}", store.id()),
                FillLookup::Isbn(isbn) => format!("{}:isbn:{isbn}", store.id()),
                FillLookup::Asin(asin) => format!("{}:asin:{asin}", store.id()),
            })
            .collect()
    }

    /// Listing editions never take every slot from the ISBN stores, and a
    /// store whose product id is the ISBN is not asked for it twice.
    #[test]
    fn the_isbn_stores_keep_a_turn_and_are_not_asked_twice() {
        let (listing, _) = store("graphicaudio", false, true, "From GA.");
        let (libro, _) = store("libro", true, true, "From Libro.");
        let mut registry = SourceRegistry::new();
        registry.register(listing);
        registry.register(libro);

        let many = query(
            &[
                ("graphicaudio", "1"),
                ("graphicaudio", "2"),
                ("graphicaudio", "3"),
            ],
            Some("9780000000001"),
        );
        assert_eq!(
            plan_ids(&store_fill_plan(&many, &registry)),
            vec!["1", "2", "libro:isbn:9780000000001"]
        );

        let same = query(&[("libro", "9780000000001")], Some("9780000000001"));
        assert_eq!(
            plan_ids(&store_fill_plan(&same, &registry)),
            vec!["libro:9780000000001"]
        );
    }

    /// A store that knows books by ASIN and lists reviews, with its canned
    /// record and its call log.
    fn asin_store(
        id: &'static str,
        fails: bool,
        description: Option<&str>,
    ) -> (Arc<dyn ContentSource>, Arc<std::sync::Mutex<Vec<String>>>) {
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let store = DetailStore {
            id,
            by_isbn: false,
            by_product_id: false,
            by_asin: true,
            answer: Some(CatalogHit {
                product_id: format!("{id}-1"),
                title: "Mistborn".into(),
                description: description.map(Into::into),
                rating_overall: Some(4.5),
                rating_count: Some(20),
                ..CatalogHit::default()
            }),
            fails,
            hangs: false,
            calls: calls.clone(),
            listed: Vec::new(),
        };
        (Arc::new(store), calls)
    }

    /// Details by ASIN come from a store that knows ASINs when no metadata
    /// provider is deployed, and a store that fails leaves the answer open.
    #[tokio::test]
    async fn details_by_asin_come_from_the_stores_that_know_it() {
        for (fails, settled) in [(false, true), (true, false)] {
            let (first, _) = asin_store("first", fails, None);
            let (second, calls) = asin_store("second", false, Some("A blurb."));
            let mut registry = SourceRegistry::new();
            registry.register(first);
            registry.register(second);
            let stores = asin_stores(&registry);
            let (meta, settlement) = add_asin_detail(None, "B00DETAIL1", "uk", &stores).await;
            let meta = meta.expect("found");
            assert_eq!(meta.rating_count, Some(20));
            assert_eq!(matches!(settlement, Settlement::Settled), settled);
            assert_eq!(calls.lock().unwrap().is_empty(), !fails);
        }
    }

    /// The reviews of the first store that has some, asked for once however
    /// often they are shown; a failed store is asked again.
    #[tokio::test]
    async fn reviews_come_from_the_first_store_with_some() {
        let ask = |asin: &str| TitleReviewsQuery {
            asin: asin.into(),
            region: String::new(),
            page: 0,
            page_size: 5,
            sort_by: "recent".into(),
        };
        let (none, none_calls) = asin_store("none", false, None);
        let (some, some_calls) = asin_store("some", false, Some("Well read."));
        let mut registry = SourceRegistry::new();
        registry.register(none);
        registry.register(some);
        for _ in 0..2 {
            let page = resolve_title_reviews(&ask(" b00review1 "), &registry).await;
            assert_eq!(page.asin, "B00REVIEW1");
            assert_eq!((page.page, page.has_more), (1, true));
            assert_eq!(page.sort_by, "MostRecent");
            assert_eq!(page.reviews.len(), 1);
            assert_eq!(page.reviews[0].body, "Well read.");
        }
        assert_eq!(*none_calls.lock().unwrap(), ["reviews:B00REVIEW1:1"]);
        assert_eq!(*some_calls.lock().unwrap(), ["reviews:B00REVIEW1:1"]);

        let (down, down_calls) = asin_store("down", true, None);
        let mut registry = SourceRegistry::new();
        registry.register(down);
        for _ in 0..2 {
            let page = resolve_title_reviews(&ask("B00REVIEW2"), &registry).await;
            assert!(page.reviews.is_empty());
        }
        assert_eq!(down_calls.lock().unwrap().len(), 2);

        // Nobody to ask.
        let page = resolve_title_reviews(&ask("B00REVIEW3"), &SourceRegistry::new()).await;
        assert!(page.reviews.is_empty() && !page.has_more);
    }
}
