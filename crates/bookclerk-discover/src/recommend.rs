//! Recommendation engine: storefront candidates scored against local taste.
//!
//! Flow:
//! 1. Build local taste seeds (finished / rated / listening)
//! 2. Expand **unowned** candidates from storefronts (Libro, Audible, Chirp, GA)
//! 3. Score those candidates with local signals + embedding similarity
//!    (series completion + active listening are first-class heuristics)
//! 4. Merge open title requests; attach purchase hints

use std::collections::{HashMap, HashSet};

use bookclerk_library::{GlobalQueueEntry, LibraryStore, TasteTitle};
use bookclerk_source::SourceRegistry;

use crate::listening::ListeningSignal;

use crate::candidates::{gather_storefront_candidates, select_taste_seeds, CandidateFetchOptions};
use crate::dramatised::HeldDramatisations;
use crate::embed::{
    bytes_to_vector, cosine, embed_text, is_stand_in, text_hash, text_vectors, EmbedFields,
    VectorSource,
};
use crate::error::Result;
use crate::identity::{
    merge_recommendation, push_edition, push_shelf_category, recommendation_map_key,
    same_edition_identifiers, StoreEdition,
};
use crate::precompute::{follows_writer_or_series, from_a_follow, only_pool_listed};
use crate::purchase::{
    purchase_hints_for, seed_purchase_hint, seed_source_is_trusted, PurchaseHint,
};
use crate::taste_profile::{BookFit, RowInterest, SemanticProfile};

/// Per open wish on the global queue. Large enough that multi-user demand
/// dominates typical local taste scores (~1–25) while recommend signals still
/// order titles that share the same wish count.
pub const WISH_COUNT_WEIGHT: f64 = 40.0;

/// Tunables for [`recommend`].
#[derive(Debug, Clone)]
pub struct RecommendOptions {
    /// Maximum number of recommendations to return.
    pub limit: usize,
    /// The vectors compared for similarity: the space the library's
    /// rankings read, and what embeds a text that has no vector there.
    pub vectors: VectorSource,
    /// Marketplace / region code (`us`, `uk`, …) for catalog lookups.
    pub region: String,
    /// When true, attach buy links to each recommendation.
    pub include_purchase_hints: bool,
    /// When set, only listening rows for this external user influence ranking.
    /// Provider-agnostic — any integration that synced that user id.
    pub external_user_id: Option<String>,
    /// When false, ignore `listening_progress` entirely (owned-library taste only).
    /// Listening is always optional: empty/missing progress simply adds no signal.
    pub include_listening: bool,
    /// When non-empty, only use listening rows from these integration ids
    /// (`audiobookshelf`, plugin ids, …). Empty = all providers.
    pub listening_providers: Vec<String>,
    /// Pull unowned titles from storefront catalogs (the primary path).
    pub fetch_storefront_candidates: bool,
    /// Max owned titles used as storefront related-search seeds.
    pub storefront_seed_limit: usize,
    /// Hard cap on outbound catalog calls during recommend.
    pub storefront_max_remote_calls: usize,
    /// Drop GraphicAudio Magento series-set SKUs from discovery candidates.
    pub exclude_graphicaudio_series_sets: bool,
    /// Shelf kinds / ids to hide (`finish_series`, `author`, `genre`, `from_store`, …).
    /// Empty = offer every shelf Discover can build.
    pub disabled_shelves: Vec<String>,
    /// The preferred language as saved (a code, or `__all__` for every
    /// language); `None` detects the languages from the taste. Read by the
    /// ranking that uses no stored taste ([`recommend_feed`]); a stored
    /// taste takes it from its subject's preferences.
    pub discover_language: Option<String>,
    /// When false, skip embedding similarity and use heuristic ranking only.
    pub embeddings_enabled: bool,
}

impl Default for RecommendOptions {
    fn default() -> Self {
        Self {
            limit: 20,
            vectors: VectorSource::stand_in(),
            region: String::from("us"),
            include_purchase_hints: true,
            external_user_id: None,
            include_listening: true,
            listening_providers: Vec::new(),
            fetch_storefront_candidates: true,
            storefront_seed_limit: 8,
            storefront_max_remote_calls: 32,
            exclude_graphicaudio_series_sets: false,
            disabled_shelves: Vec::new(),
            discover_language: None,
            embeddings_enabled: true,
        }
    }
}

/// One ranked recommendation (typically an unowned storefront title).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct Recommendation {
    /// Library `works.id` of the work the card's edition belongs to, when
    /// the library's data model places it (a wish, or a store listing from
    /// the shared listing pool). Cards for one work are one card.
    #[schema(example = "5b7e2c1d-8a4f-4e3b-9c6d-2f1a0b9e8d7c")]
    pub work_id: Option<String>,
    /// `expressions.id` of the card's edition, when known: the recording
    /// (or text) it is. Only listings of this expression add prices to the
    /// card. Used while ranking; never stored or sent.
    #[serde(skip)]
    pub expression_id: Option<String>,
    /// Points of [`Self::score`] that come from the card's fit to the
    /// subject's taste by meaning (its taste axes, or the seed centroid
    /// without them); 0 when the card does not count as similar. The
    /// "Similar to your books and wishes" shelf is ordered by it, so that
    /// shelf shows what the taste is about and not who wrote or read it.
    /// Kept only while a feed is built, not stored or served.
    #[serde(skip)]
    pub taste_points: f64,
    /// The interest of the subject's taste profile the card ranks by, when
    /// it fits one. The "Similar to your books and wishes" shelf and the
    /// store shelves share their rows out by it, so each interest has about
    /// as much of a row as it has of the taste.
    /// Kept only while a feed is built, not stored or served.
    #[serde(skip)]
    pub taste_interest: Option<RowInterest>,
    /// Whether only a genre the stores were browsed by brought the card
    /// here, and the subject's taste, measured by meaning, holds nothing
    /// like it; or it is for children, the taste holds next to no
    /// children's books, and nobody follows its series or author. Such a card stays off the "Popular in" and
    /// "Picked for you on" shelves; a store's own list still shows it.
    /// Kept only while a feed is built, not stored or served.
    #[serde(skip)]
    pub off_taste: bool,
    /// Whether the card is a dramatisation and the subject passes those
    /// over. It then stays off every shelf an [`Self::off_taste`] card
    /// stays off, and off the "Because you like" genre shelves and
    /// "Similar to your books and wishes".
    /// Kept only while a feed is built, not stored or served.
    #[serde(skip)]
    pub passed_over: bool,
    /// Whether the card is a dramatisation that gives the work's card to a
    /// narration whatever their scores: the subject passes dramatisations
    /// over, or holds the card's series as narrated.
    /// Kept only while a feed is built, not stored or served.
    #[serde(skip)]
    pub yields: bool,
    /// How close the card is by meaning to each of the subject's wished
    /// works the ranking was given: `(work id, cosine)`, in the order of
    /// those wishes, for the wishes whose work and the card's text both
    /// have a model vector. A "Because you wishlisted" shelf takes the
    /// cards nearest its wish from here as well as the stores' related
    /// titles, so the shelf holds books like the wish and not only books
    /// by its author. Kept only while a feed is built, not stored or
    /// served.
    #[serde(skip)]
    pub wish_fits: Vec<(String, f32)>,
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
    #[schema(example = "4")]
    pub series_index: Option<String>,
    /// Audible / Amazon ASIN when this edition is sold on Audible.
    #[schema(example = "B002V0QK4C")]
    pub asin: Option<String>,
    /// Canonical ISBN-13 (or ISBN-10 normalized) when published.
    #[schema(example = "9780441478125")]
    pub isbn: Option<String>,
    /// Ranking score (higher is better); units are algorithm-specific.
    #[schema(example = 120.87)]
    pub score: f64,
    /// Short human-readable explanations for why this item was ranked here.
    #[schema(example = json!(["wishlisted by 3 people", "matches liked author (Ursula K. Le Guin)"]))]
    pub reasons: Vec<String>,
    /// Buy / open-in-store links with optional member vs list pricing.
    pub purchase_hints: Vec<PurchaseHint>,
    /// True when sourced from an open title request rather than storefront discovery.
    #[schema(example = true)]
    pub from_request: bool,
    /// Wishlist / title-request UUID when this card came from a request.
    #[schema(example = "7c1e5a2b-3d4f-4e6a-9b8c-0d1e2f3a4b5c")]
    pub request_uuid: Option<String>,
    /// For a card that came from a request-queue entry, the kind of
    /// recording the entry's wishes name; absent for a store card and for
    /// an entry of wishes for any recording.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<bookclerk_library::RecordingTrack>,
    /// For a card that came from a request-queue entry, true when only
    /// wishes naming [`Self::recording`] belong to it (see
    /// [`RankedQueueEntry::own_track_only`]).
    #[schema(example = false)]
    #[serde(default)]
    pub own_track_only: bool,
    /// Wishes for other recordings of the card's work whose cards were
    /// folded into this one (their `request_uuid`s): their wishers and
    /// reasons count toward the card, so the stored feed is stale once one
    /// of them is satisfied.
    #[schema(example = json!(["9c1d4e2a-7b3f-4a6e-8d5c-1f0e2b3a4c5d"]))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub folded_request_uuids: Vec<String>,
    /// Storefront that proposed this title (`audible`, `libro`, …).
    #[schema(example = "libro")]
    pub candidate_source: Option<String>,
    /// Storefront product id of the edition that produced this card.
    #[schema(example = "9780441478125")]
    pub candidate_product_id: Option<String>,
    /// All known storefront editions (for multi-store purchase links).
    #[serde(default)]
    pub store_editions: Vec<StoreEdition>,
    /// Categories/subjects copied from the taste seed that produced this hit.
    #[schema(example = "Science Fiction & Fantasy > Science Fiction")]
    pub seed_categories: Option<String>,
    /// Stable shelf-kind tags for prefs (`finish_series`, `author`, …).
    /// Dynamic shelf titles stay in `build_discover_feed`; membership uses these.
    /// Store feed shelves are the exception: a card sits on one by the
    /// feed's ranks of its store editions, and carries no `feed` tag.
    #[serde(default)]
    #[schema(example = json!(["finish_series", "author"]))]
    pub categories: Vec<String>,
    /// Stable bibliographic key for wishlist / merge (`isbn:` / `asin:` / `soft:`…).
    #[serde(default)]
    #[schema(example = "isbn:9780441478125")]
    pub work_key: String,
    /// Cover art URL when known from a storefront catalog hit or wishlist row.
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
    /// shelves rank it; absent when that is not known. Set when the card is
    /// served, never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taste_match: Option<bookclerk_library::MatchPercent>,
    /// Optional bibliographic extras from storefront catalog / Audnexus.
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
    /// Candidate genres (not taste-seed `seed_categories`).
    #[serde(default)]
    #[schema(example = "Science Fiction, Classics")]
    pub genres: Option<String>,
    /// BCP-47 / storefront language code (`en`, `de`, …) when known.
    #[serde(default)]
    #[schema(example = "en")]
    pub language: Option<String>,
    /// When `Some(true)`, a storefront marks the edition explicit (adult)
    /// content; `None` when none said (a wishlist entry says nothing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = false)]
    pub is_explicit: Option<bool>,
    /// Distinct people who have this title on an open wishlist.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wishers: Vec<bookclerk_library::QueueWisher>,
    /// Number of distinct users who wishlisted this title (may exceed `wishers.len()`).
    #[serde(default, skip_serializing_if = "wish_count_is_zero")]
    #[schema(example = 3)]
    pub wish_count: i64,
    /// Title of the book or wish the storefront was asked about to find this
    /// card, when it came from such an expansion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Dune")]
    pub seed_title: Option<String>,
    /// Starter genre this card was browsed from while the taste was thin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "Science Fiction")]
    pub starter_genre: Option<String>,
    /// Branches of this library that currently list this title (they
    /// answered a catalog lookup for its work). Filled when the feed is
    /// read, never stored with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub available_through: Vec<crate::availability::BranchAvailability>,
}

/// Per-book multipliers on taste weight, keyed by book uuid; a book that is
/// not listed counts in full. Household books blended into a member's taste
/// carry a multiplier below one.
pub(crate) type TasteWeights = HashMap<String, f64>;

/// The multiplier `weights` gives `book` (one when unlisted).
fn taste_multiplier(weights: &TasteWeights, book: &TasteTitle) -> f64 {
    weights.get(&book.work_id).copied().unwrap_or(1.0)
}

/// The multiplier `weights` gives a listening `row`: its book's multiplier,
/// so a blended household listen counts as much as the book it is for (one
/// when the row names no listed book).
fn listening_multiplier(weights: &TasteWeights, row: &ListeningSignal) -> f64 {
    row.work_id
        .as_deref()
        .and_then(|work| weights.get(work))
        .copied()
        .unwrap_or(1.0)
}

/// True when `wish_count` should be omitted from JSON (zero / unset).
fn wish_count_is_zero(n: &i64) -> bool {
    *n == 0
}

/// Global wishlist queue entry ranked by overall/operator recommend taste +
/// heavy wish-count weight (shared order; not per-viewer personalized).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct RankedQueueEntry {
    /// Stable map key for this work (`isbn:…`, `asin:…`, or soft title+author).
    #[schema(example = "isbn:9780441478125")]
    pub work_key: String,
    /// The work every wish of this entry is for. Wishes for one work in one
    /// kind of recording are one entry even when their `work_key`s differ,
    /// so a client matches its own wishes on this id and `recording` first
    /// and on `work_key` otherwise.
    #[schema(example = "0b7e2c1d-5f3a-4e6b-9c8d-1a2b3c4d5e6f")]
    pub work_id: String,
    /// The kind of recording the entry's wishes name; absent when they name
    /// no edition (any recording satisfies them). One work wished in two
    /// recordings is two entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<bookclerk_library::RecordingTrack>,
    /// True when only wishes naming `recording` belong to the entry, because
    /// the work is wished in several recordings and wishes for any recording
    /// of it are an entry of their own. A client matches its own wish for
    /// any recording to a tracked entry only while this is false.
    #[schema(example = false)]
    #[serde(default)]
    pub own_track_only: bool,
    /// Identifies the entry: its work and, when its wishes name one, their
    /// kind of recording (`work#narration:full:en`). Compare it; never
    /// parse it.
    #[schema(example = "0b7e2c1d-5f3a-4e6b-9c8d-1a2b3c4d5e6f#dramatisation:full:en")]
    pub entry_key: String,
    /// Display title as shown on the storefront or library card.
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
    /// How well the book goes with the caller's taste, 0 to 100, as their
    /// shelves rank it; absent when that is not known. Set when the queue
    /// is served, never stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taste_match: Option<bookclerk_library::MatchPercent>,
    /// Number of distinct users who wishlisted this title.
    #[schema(example = 3)]
    pub wish_count: i64,
    /// Distinct people who have this title on an open wishlist.
    #[serde(default)]
    pub wishers: Vec<bookclerk_library::QueueWisher>,
    /// Sample Bookclerk user UUIDs who requested this title (privacy-capped).
    #[schema(example = json!(["0b7e2c1d-5f3a-4e6b-9c8d-1a2b3c4d5e6f"]))]
    pub sample_uuids: Vec<String>,
    /// UTC timestamp of the earliest wishlist request for this work.
    #[schema(example = "2026-09-02T08:15:00Z")]
    pub first_requested_at: chrono::DateTime<chrono::Utc>,
    /// UTC timestamp of the latest wishlist request for this work.
    #[schema(example = "2026-10-29T10:12:00Z")]
    pub last_requested_at: chrono::DateTime<chrono::Utc>,
    /// Final rank score (`taste_score + wish_count * `[`WISH_COUNT_WEIGHT`]).
    #[schema(example = 120.61)]
    pub score: f64,
    /// Local taste / embedding component before the wish-count boost.
    #[schema(example = 0.61)]
    pub taste_score: f64,
    /// Short human-readable explanations for why this item was ranked here.
    #[schema(example = json!(["wishlisted by 3 people", "matches liked author (Ursula K. Le Guin)"]))]
    pub reasons: Vec<String>,
}

impl RankedQueueEntry {
    /// Ranks a global-queue row by combining local taste with a multi-user wishlist boost.
    pub(crate) fn from_global(
        entry: GlobalQueueEntry,
        taste_score: f64,
        mut reasons: Vec<String>,
    ) -> Self {
        if entry.wish_count > 1 {
            reasons.push(format!("wishlisted by {} people", entry.wish_count));
        } else if entry.wish_count == 1 {
            reasons.push(String::from("on the wishlist"));
        }
        let score = combine_wishlist_score(taste_score, entry.wish_count);
        Self {
            cover_path: None,
            taste_match: None,
            entry_key: entry.entry_key(),
            recording: entry.recording,
            own_track_only: entry.own_track_only,
            work_key: entry.work_key,
            work_id: entry.work_id,
            title: entry.title,
            authors: entry.authors,
            asin: entry.asin,
            isbn: entry.isbn,
            cover_url: entry.cover_url,
            wish_count: entry.wish_count,
            wishers: entry.wishers,
            sample_uuids: entry.sample_uuids,
            first_requested_at: entry.first_requested_at,
            last_requested_at: entry.last_requested_at,
            score,
            taste_score,
            reasons,
        }
    }
}

/// Combine local recommend taste with a heavy multi-user wishlist boost.
///
/// # Arguments
///
/// * `taste_score` - `taste_score` input for this call.
/// * `wish_count` - Numeric `wish_count` value for this call.
///
/// # Returns
///
/// `f64` result.
#[must_use]
pub fn combine_wishlist_score(taste_score: f64, wish_count: i64) -> f64 {
    taste_score.max(0.0) + (wish_count.max(0) as f64) * WISH_COUNT_WEIGHT
}

/// Per-series local signal used for completion / listening heuristics.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct SeriesAffinity {
    /// Owned titles in this series (any acquire status).
    pub(crate) owned_count: usize,
    /// Owned titles in this series held as a dramatisation.
    dramatised_count: usize,
    /// Owned titles in this series held as another recording; a title may
    /// be held as both.
    narrated_count: usize,
    /// Owned titles in this series marked finished.
    finished_count: usize,
    /// Owned books in this series that have listening activity.
    listening_count: usize,
    /// At least one in-progress (not finished) listen in this series.
    active_listening: bool,
    /// Max continuous engagement among in-progress titles (≈0–6).
    active_listen_weight: f64,
    /// Sum of continuous engagement across listened titles in the series.
    pub(crate) listen_engagement_sum: f64,
    /// Highest parsed series index among owned titles, used to boost the next book.
    max_owned_index: Option<f64>,
}

/// Every work the household holds, with everyone's finishes, ratings and
/// tags merged onto it.
///
/// # Errors
///
/// Returns the library read error.
pub(crate) async fn household_taste(library: &LibraryStore) -> Result<Vec<TasteTitle>> {
    let mut titles = library.taste_titles().await?;
    let work_ids: Vec<String> = titles.iter().map(|t| t.work_id.clone()).collect();
    let states = library.user_title_states_for_works(&work_ids).await?;
    bookclerk_library::apply_user_states(&mut titles, &states, &[]);
    Ok(titles)
}

/// Build ranked recommendations for the operator (or a specific external user).
///
/// # Arguments
///
/// * `library` - Open library store used for reads/writes.
/// * `registry` - Configured content-source or integration registry.
/// * `opts` - Options struct for this operation.
///
/// # Returns
///
/// On success, the inner `Vec<Recommendation>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn recommend(
    library: &LibraryStore,
    registry: &SourceRegistry,
    opts: &RecommendOptions,
) -> Result<Vec<Recommendation>> {
    let books = household_taste(library).await?;
    let (mut recs, _) = recommend_all(library, registry, &books, opts).await?;
    recs.truncate(opts.limit);
    Ok(recs)
}

/// Personalized Discover feed (Netflix-style shelves) from the same candidate pool.
///
/// # Arguments
///
/// * `library` - Open library store used for reads/writes.
/// * `registry` - Configured content-source or integration registry.
/// * `opts` - Options struct for this operation.
///
/// # Returns
///
/// On success, the inner `crate::shelves::DiscoverFeed` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn recommend_feed(
    library: &LibraryStore,
    registry: &SourceRegistry,
    opts: &RecommendOptions,
) -> Result<crate::shelves::DiscoverFeed> {
    // One library read serves both the candidates and the shelf taste.
    let books = household_taste(library).await?;
    let (recs, feeds) = recommend_all(library, registry, &books, opts).await?;
    let listening = load_listening(library, opts).await?;
    let taste = shelf_taste(&books, &TasteWeights::new(), &listening);
    Ok(feed_from_recommendations(
        &recs,
        &taste,
        opts,
        crate::shelves::ShelfLayout::partitioned(opts.limit.clamp(12, 48)),
        &[],
        &feeds,
    ))
}

/// Groups ranked recommendations into shelves for one taste.
///
/// # Arguments
///
/// * `recs` - Ranked recommendations (any order; shelves sort them).
/// * `taste` - The shelf taste, from [`shelf_taste`] plus the subject's
///   wishes and linked stores.
/// * `opts` - Supplies the hidden shelves.
/// * `layout` - How deep shelves go and how much of each row is fresh.
/// * `previous` - Shelf ids of the feed this one replaces, so its headings
///   hold still.
/// * `feeds` - The stores' ranked lists, one shelf each.
pub(crate) fn feed_from_recommendations(
    recs: &[Recommendation],
    taste: &crate::shelves::ShelfTaste,
    opts: &RecommendOptions,
    layout: crate::shelves::ShelfLayout,
    previous: &[String],
    feeds: &[crate::shelves::FeedShelf],
) -> crate::shelves::DiscoverFeed {
    crate::shelves::build_discover_feed_with(
        recs,
        taste,
        layout,
        previous,
        &opts.disabled_shelves,
        feeds,
    )
}

/// Ranks every entry of the shared request queue against **household**
/// taste, for the `discover_request_queue` job to store.
///
/// This ranking is **not** personalized: portal `external_user_id` filters are
/// ignored so every viewer sees the same shared queue order (the household
/// library and all listening progress). Every wish names its work, so one
/// ranking per work matches the entry the read builds.
///
/// Only taste is ranked here: the wish-count boost and the wish reasons are
/// added when the queue is read, from the live counts, so a new wish moves an
/// entry before the next pass. Entries the library already holds are kept
/// with `owned` set, so the read can hide them.
///
/// # Arguments
///
/// * `library` - Open library store.
/// * `opts` - Ranking options (embedder, listening filters).
///
/// # Returns
///
/// One ranking per merged queue entry (empty when the queue is).
///
/// # Errors
///
/// Returns the library read error, or the embedder's open error.
pub async fn rank_request_queue_taste(
    library: &LibraryStore,
    opts: &RecommendOptions,
) -> Result<Vec<bookclerk_library::QueueRank>> {
    let mut opts = opts.clone();
    opts.external_user_id = None;

    let queue = library.list_global_request_queue().await?;
    if queue.is_empty() {
        return Ok(Vec::new());
    }

    let books = household_taste(library).await?;
    let listening = load_listening(library, &opts).await?;
    let profile =
        build_taste_profile(library, &books, &TasteWeights::new(), &listening, &opts).await?;
    let texts: Vec<String> = queue.iter().map(queue_entry_text).collect();
    let works: Vec<String> = queue.iter().map(|entry| entry.work_id.clone()).collect();
    let similarity = TasteSimilarity::load(library, &profile, &opts, &texts, &works).await?;

    let held = satisfied_queue_entries(library, &queue).await?;
    let mut ranks = Vec::with_capacity(queue.len());
    for (entry, text) in queue.into_iter().zip(&texts) {
        let owned = held.contains(&entry.entry_key());
        let (taste_score, reasons, _) = if owned {
            (0.0, Vec::new(), Vec::new())
        } else {
            score_work_against_taste(
                entry.authors.as_deref(),
                None,
                None,
                None,
                &profile,
                similarity.boost_of(text, Some(&entry.work_id)),
                similarity.person_share_of(text, Some(&entry.work_id)),
            )
        };
        ranks.push(bookclerk_library::QueueRank {
            entry_key: entry.entry_key(),
            owned,
            taste_score,
            reasons,
        });
    }
    Ok(ranks)
}

/// Load optional listening rows for ranking (empty when disabled / no providers).
async fn load_listening(
    library: &LibraryStore,
    opts: &RecommendOptions,
) -> Result<Vec<ListeningSignal>> {
    if !opts.include_listening {
        return Ok(Vec::new());
    }
    let mut rows = library
        .list_listening_progress(opts.external_user_id.as_deref())
        .await?;
    if !opts.listening_providers.is_empty() {
        rows.retain(|r| {
            opts.listening_providers
                .iter()
                .any(|p| p.eq_ignore_ascii_case(&r.provider))
        });
    }
    ListeningSignal::load(library, rows).await
}

/// Full scored candidate pool (not truncated) used by flat list + shelves,
/// and one shelf per feed the stores publish.
///
/// `books` is the library as the caller read it, so one call reads it once.
async fn recommend_all(
    library: &LibraryStore,
    registry: &SourceRegistry,
    books: &[TasteTitle],
    opts: &RecommendOptions,
) -> Result<(Vec<Recommendation>, Vec<crate::shelves::FeedShelf>)> {
    let (owned_asins, owned_isbns, owned_product_keys) = owned_identity_sets(books);

    let listening = load_listening(library, opts).await?;
    let seeds = select_taste_seeds(books, &engagement_by_book(&listening));
    let mut candidates = Vec::new();
    let mut feeds = Vec::new();
    // A library with no taste seeds yet still asks the storefronts: their
    // feeds and deals need no seed.
    if opts.fetch_storefront_candidates {
        let fetch_opts = CandidateFetchOptions {
            region: opts.region.clone(),
            seed_limit: opts.storefront_seed_limit,
            max_remote_calls: opts.storefront_max_remote_calls,
            exclude_graphicaudio_series_sets: opts.exclude_graphicaudio_series_sets,
            ..CandidateFetchOptions::default()
        };
        candidates = gather_storefront_candidates(
            registry,
            &seeds,
            &owned_asins,
            &owned_isbns,
            &owned_product_keys,
            &fetch_opts,
            &mut feeds,
        )
        .await?;
    }
    let RankedCandidates {
        recommendations: recs,
        missing_vectors: _,
    } = rank_candidates(
        library,
        registry,
        &chosen_or_reader_languages(opts, books, &listening),
        TasteToRank {
            scores: build_taste_scores(books, &TasteWeights::new(), &listening),
            semantic: None,
            wishes: &[],
        },
        candidates,
        opts,
    )
    .await?;
    Ok((recs, feeds))
}

/// The languages of a ranking made without a stored taste: the preferred
/// language in `opts`, else the ones [`reader_languages`] detects.
fn chosen_or_reader_languages(
    opts: &RecommendOptions,
    books: &[TasteTitle],
    listening: &[ListeningSignal],
) -> ShelfLanguages {
    ShelfLanguages::of_preference(opts.discover_language.as_deref())
        .unwrap_or_else(|| reader_languages(books, &TasteWeights::new(), listening))
}

/// Strongest listening engagement per book uuid (rows without a book are skipped).
pub(crate) fn engagement_by_book(listening: &[ListeningSignal]) -> HashMap<String, f64> {
    let mut by_uuid: HashMap<String, f64> = HashMap::new();
    for row in listening {
        let weight = listening_engagement(row);
        if weight <= 0.0 {
            continue;
        }
        if let Some(uuid) = &row.work_id {
            by_uuid
                .entry(uuid.clone())
                .and_modify(|e| *e = (*e).max(weight))
                .or_insert(weight);
        }
    }
    by_uuid
}

/// ASINs, canonical ISBNs and `source:product` keys the household owns.
///
/// # Returns
///
/// `(asins, isbns, product_keys)`; ASINs upper-cased, ISBNs canonicalized,
/// product keys both as `source:product_id` and bare `product_id`.
pub(crate) fn owned_identity_sets(
    books: &[TasteTitle],
) -> (HashSet<String>, HashSet<String>, HashSet<String>) {
    let owned_asins: HashSet<String> = books
        .iter()
        .filter_map(|b| b.asin.clone())
        .map(|s| s.to_ascii_uppercase())
        .collect();
    let owned_isbns: HashSet<String> = books
        .iter()
        .filter_map(|b| b.isbn.as_deref())
        .map(bookclerk_enrich::canonicalize_isbn)
        .filter(|s| !s.is_empty())
        .collect();
    let owned_product_keys: HashSet<String> = books
        .iter()
        .flat_map(|b| {
            [
                format!("{}:{}", b.source, b.product_id),
                b.product_id.clone(),
            ]
        })
        .collect();
    (owned_asins, owned_isbns, owned_product_keys)
}

/// The taste [`rank_candidates`] ranks against.
pub(crate) struct TasteToRank<'w> {
    /// What the taste likes ([`build_taste_scores`] of the subject's
    /// books, weights and listening).
    pub scores: TasteScores,
    /// The taste's stored profile, when it has one: candidates are
    /// measured against its axes as they stand ([`SemanticProfile::fit`]),
    /// whatever else is ranked beside them.
    pub semantic: Option<SemanticProfile>,
    /// Work ids of the subject's wishes that head shelves; each candidate
    /// records how close it is to them ([`Recommendation::wish_fits`]).
    pub wishes: &'w [String],
}

/// What [`rank_candidates`] ranked.
pub(crate) struct RankedCandidates {
    /// Every recommendation, highest score first.
    pub recommendations: Vec<Recommendation>,
    /// Hashes of the texts ranked without a vector although the taste
    /// measures them by one: the model was away, ran out of time, or this
    /// node has none.
    pub missing_vectors: Vec<String>,
}

/// Scores storefront candidates and open wishlist works against one taste.
///
/// # Arguments
///
/// * `library` - Library store (wishlist queue, stored embeddings).
/// * `registry` - Storefronts, used only for live purchase hints when asked.
/// * `languages` - The languages the shelves are in: the one the person
///   chose, or those they listen in ([`reader_languages`] of the taste
///   books); candidates in another language are dropped.
/// * `taste` - The taste ranked against: what it likes, its profile and
///   its wishes ([`TasteToRank`]).
/// * `candidates` - Unowned storefront candidates, already merged by identity;
///   those for a work the library holds are dropped here
///   ([`retain_unowned_works`]).
/// * `opts` - Ranking options.
///
/// # Returns
///
/// Every recommendation, and the texts that had no vector.
///
/// # Errors
///
/// Returns the library read error.
pub(crate) async fn rank_candidates(
    library: &LibraryStore,
    registry: &SourceRegistry,
    languages: &ShelfLanguages,
    taste: TasteToRank<'_>,
    candidates: Vec<crate::candidates::StorefrontCandidate>,
    opts: &RecommendOptions,
) -> Result<RankedCandidates> {
    let TasteToRank {
        scores,
        semantic,
        wishes,
    } = taste;
    let candidates = retain_reader_languages(candidates, languages);
    let candidates = retain_unowned_works(library, candidates).await?;
    let profile = TasteProfile::from_scores(library, scores, semantic, opts).await?;
    let queue = library.list_global_request_queue().await?;
    let candidate_texts: Vec<String> = candidates.iter().map(candidate_text).collect();
    let queue_texts: Vec<String> = queue.iter().map(queue_entry_text).collect();
    let all_texts: Vec<String> = candidate_texts
        .iter()
        .chain(&queue_texts)
        .cloned()
        .collect();
    // A wished title can be on one of the taste's axes: its card is
    // measured by the work's own vector, without itself, as the radar
    // measures it.
    let works: Vec<String> = candidates
        .iter()
        .filter_map(|c| c.work_id.clone())
        .chain(queue.iter().map(|entry| entry.work_id.clone()))
        .collect();
    let similarity = TasteSimilarity::load(library, &profile, opts, &all_texts, &works)
        .await?
        .with_wishes(library, &opts.vectors.space, wishes)
        .await?;
    let mut scored: HashMap<String, Recommendation> = HashMap::new();
    let settled = profile.is_settled();
    let no_children = settled
        && profile
            .childrens_share
            .is_some_and(|share| share < CHILDRENS_MIN_SHARE);
    let childrens_books = works_for_children(&candidates);

    for (c, text) in candidates.into_iter().zip(&candidate_texts) {
        let mut similar = similarity.boost_of(text, c.work_id.as_deref());
        let mut share = similarity.person_share_of(text, c.work_id.as_deref());
        // One or two children's books among hundreds are an interest of
        // their own, which any children's book is close to.
        let childrens = no_children && {
            let (source, id) = listed_work(&c);
            childrens_books.contains(&(source.to_string(), id.to_string()))
        };
        if childrens {
            similar = None;
            share = Some(0.0);
        }
        let continues = c
            .series
            .as_deref()
            .is_none_or(|series| !c.is_dramatised || profile.goes_on_dramatised(series));
        let (mut score, mut reasons, mut categories) = score_work_against_taste(
            c.authors.as_deref(),
            c.narrators.as_deref(),
            c.series.as_deref().filter(|_| continues),
            c.series_index.as_deref(),
            &profile,
            similar,
            share,
        );
        // Origin / category / deals are candidate-specific (not on wishlist rows).
        reasons.insert(0, c.origin.clone());
        let genres = genre_match(
            c.categories.as_deref(),
            c.seed_categories.as_deref(),
            &profile.liked_categories,
            share,
        );
        if !genres.reasons.is_empty() {
            score += genres.score;
            reasons.extend(genres.reasons);
            push_shelf_category(&mut categories, "genre");
        }
        if c.origin.contains("related") {
            push_shelf_category(&mut categories, "because");
        }
        // A book of a series or person the subject follows: they asked to
        // see these.
        if from_a_follow(&c.origin) {
            score += 2.0;
            push_shelf_category(&mut categories, "follows");
        }
        // A dramatisation counts as much as the taste takes to them, but
        // for one of a series held dramatised, or of a series or person
        // the subject follows. Only the latter is on the general shelves
        // of someone who passes dramatisations over.
        let weighed = c.is_dramatised
            && !categories
                .iter()
                .any(|kind| kind == "finish_series" || kind == "follows");
        let liking = if weighed {
            profile.dramatisations.weight()
        } else {
            1.0
        };
        let off_taste = settled
            && (off_taste(&c, &categories, share)
                || (childrens && !follows_writer_or_series(&c.origin)));
        let passed_over = c.is_dramatised
            && profile.dramatisations.avoided()
            && !categories.iter().any(|kind| kind == "follows");
        if c.starter_genre.is_some() {
            push_shelf_category(&mut categories, "starter_genre");
        }
        push_shelf_category(&mut categories, "from_store");

        let mut rec = listed_card(c, &opts.region);
        rec.taste_points = similar.map_or(0.0, |similar| similar.score) * f64::from(liking);
        rec.taste_interest = similar.and_then(|similar| similar.interest);
        rec.off_taste = off_taste;
        rec.passed_over = passed_over;
        rec.yields = passed_over || !continues;
        rec.wish_fits = similarity.wish_fits_of(text);
        // A fit below zero is no liking to scale down: scaled, it would rise.
        for (_, fit) in &mut rec.wish_fits {
            *fit = fit.min(*fit * liking);
        }
        rec.score = score * f64::from(liking);
        rec.reasons = reasons;
        rec.categories = categories;
        rec.work_key = recommendation_map_key(&rec);
        upsert_recommendation(&mut scored, rec);
    }

    // Global wishlist works: recommend taste + heavy multi-user wish boost.
    let held_wishes = satisfied_queue_entries(library, &queue).await?;
    for (entry, text) in queue.into_iter().zip(&queue_texts) {
        if held_wishes.contains(&entry.entry_key()) {
            continue;
        }
        let similar = similarity.boost_of(text, Some(&entry.work_id));
        let (taste_score, mut reasons, mut categories) = score_work_against_taste(
            entry.authors.as_deref(),
            None,
            None,
            None,
            &profile,
            similar,
            similarity.person_share_of(text, Some(&entry.work_id)),
        );
        if entry.wish_count > 1 {
            reasons.push(format!("wishlisted by {} people", entry.wish_count));
        } else {
            reasons.push(String::from("on the wishlist"));
        }
        push_shelf_category(&mut categories, "requests");
        let store_editions: Vec<StoreEdition> = entry
            .store_editions
            .into_iter()
            .map(|e| StoreEdition::new(&e.source, &e.product_id))
            .collect();
        let purchase_hints: Vec<PurchaseHint> = entry
            .purchase_hints
            .into_iter()
            .map(|h| PurchaseHint {
                source: h.source,
                product_id: h.product_id,
                title: h.title,
                url: h.url,
                price_cents: h.price_cents,
                currency: h.currency,
                price_label: h.price_label,
                list_price_cents: h.list_price_cents,
                list_price_label: h.list_price_label,
                member_price_cents: h.member_price_cents,
                member_price_label: h.member_price_label,
                ..PurchaseHint::default()
            })
            .collect();
        let mut rec = Recommendation {
            work_id: Some(entry.work_id),
            expression_id: entry.expression_id,
            taste_points: similar.map_or(0.0, |similar| similar.score),
            taste_interest: similar.and_then(|similar| similar.interest),
            title: entry.title,
            authors: entry.authors,
            narrators: entry.narrators,
            series: entry.series,
            series_index: entry.series_index,
            asin: entry.asin,
            isbn: entry.isbn,
            score: combine_wishlist_score(taste_score, entry.wish_count),
            reasons,
            from_request: true,
            request_uuid: entry.sample_uuids.first().cloned(),
            recording: entry.recording,
            own_track_only: entry.own_track_only,
            categories,
            work_key: entry.work_key.clone(),
            cover_url: entry.cover_url,
            description: entry.description,
            subtitle: entry.subtitle,
            publisher: entry.publisher,
            length_minutes: entry.length_minutes,
            published_at: entry.published_at,
            genres: entry.genres,
            language: entry.language,
            store_editions,
            purchase_hints,
            wishers: entry.wishers,
            wish_count: entry.wish_count,
            ..Default::default()
        };
        if rec.work_key.trim().is_empty() {
            rec.work_key = recommendation_map_key(&rec);
        }
        upsert_recommendation(&mut scored, rec);
    }

    let mut recs: Vec<Recommendation> = scored.into_values().collect();

    if opts.include_purchase_hints {
        attach_purchase_hints(&mut recs, registry, opts).await;
    }

    // Sort flat list for callers that still want a single ranking. Equal
    // scores keep a fixed order (by work key, then edition), so one set
    // of inputs always ranks alike.
    recs.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.work_key.cmp(&b.work_key))
            .then_with(|| a.candidate_source.cmp(&b.candidate_source))
            .then_with(|| a.candidate_product_id.cmp(&b.candidate_product_id))
    });
    Ok(RankedCandidates {
        recommendations: recs,
        missing_vectors: similarity.missing,
    })
}

/// What a taste likes, without the embedding centroid: the part of a
/// [`TasteProfile`] that is stored with a subject's taste
/// ([`crate::stored_taste::StoredTaste`]) so a ranking need not read the
/// library again.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct TasteScores {
    /// Lowercased author → finish/rating/listen weight.
    pub(crate) liked_authors: HashMap<String, f64>,
    /// Lowercased narrator → finish/rating weight.
    pub(crate) liked_narrators: HashMap<String, f64>,
    /// Lowercased category/subject → finish/rating weight.
    pub(crate) liked_categories: HashMap<String, f64>,
    /// Lowercased series name → ownership and listening affinity.
    pub(crate) series_affinity: HashMap<String, SeriesAffinity>,
    /// How many of the taste's books are dramatisations.
    pub(crate) dramatisations: HeldDramatisations,
    /// The share of the taste's books, by weight, that are for children
    /// alone, 0 to 1; `None` when no book's genres are known.
    pub(crate) childrens_share: Option<f64>,
    /// Works whose stored embeddings make up the seed centroid.
    pub(crate) seed_work_ids: std::collections::BTreeSet<String>,
}

/// Weighted author/narrator/category likes, series affinity, and optional embedding centroid.
struct TasteProfile {
    /// Lowercased author → finish/rating/listen weight.
    liked_authors: HashMap<String, f64>,
    /// Lowercased narrator → finish/rating weight.
    liked_narrators: HashMap<String, f64>,
    /// Lowercased category/subject → finish/rating weight.
    liked_categories: HashMap<String, f64>,
    /// The share of the taste's books that are for children
    /// ([`TasteScores::childrens_share`]).
    childrens_share: Option<f64>,
    /// Lowercased series name → ownership and listening affinity.
    series_affinity: HashMap<String, SeriesAffinity>,
    /// How many of the taste's books are dramatisations.
    dramatisations: HeldDramatisations,
    /// Mean embedding of seed works when embeddings are available.
    seed_centroid: Option<Vec<f32>>,
    /// The taste's stored profile, when it has axes and this ranking can
    /// measure against them: similarity is on, the space is a model's
    /// (hash vectors do not group by meaning) and it is the profile's.
    /// Otherwise only the stand-in measures, against the one seed
    /// centroid ([`TasteSimilarity`]).
    semantic: Option<SemanticProfile>,
}

impl TasteProfile {
    /// The profile of `scores`, with the centroid of their seed works'
    /// stored embeddings and the taste's stored `semantic` profile.
    async fn from_scores(
        library: &LibraryStore,
        scores: TasteScores,
        semantic: Option<SemanticProfile>,
        opts: &RecommendOptions,
    ) -> Result<Self> {
        let seed_centroid = seed_embedding_centroid(library, &scores.seed_work_ids, opts).await?;
        let semantic = semantic.filter(|semantic| {
            opts.embeddings_enabled
                && !is_stand_in(&opts.vectors.space)
                && !semantic.axes.is_empty()
                && semantic.serves(&opts.vectors.space)
        });
        Ok(Self {
            liked_authors: scores.liked_authors,
            liked_narrators: scores.liked_narrators,
            liked_categories: scores.liked_categories,
            childrens_share: scores.childrens_share,
            series_affinity: scores.series_affinity,
            dramatisations: scores.dramatisations,
            seed_centroid,
            semantic,
        })
    }

    /// Whether a dramatisation of a book of `series` would go on with it:
    /// not when more of the held books of the series are narrations than
    /// dramatisations, and for a taste that passes dramatisations over not
    /// when any is a narration. Someone who listens to a series as narrated
    /// does not finish it with a dramatised volume.
    fn goes_on_dramatised(&self, series: &str) -> bool {
        self.series_affinity
            .get(&series.trim().to_lowercase())
            .is_none_or(|affinity| {
                affinity.narrated_count == 0
                    || (affinity.dramatised_count >= affinity.narrated_count
                        && !self.dramatisations.avoided())
            })
    }

    /// Whether the taste's axes hold enough works to say what the taste
    /// does not hold: as many as end the browsing of starter genres
    /// ([`crate::precompute::STARTER_GENRE_MIN_SEEDS`]). A thinner taste
    /// is still being found out, and those genres are there to widen it.
    fn is_settled(&self) -> bool {
        self.semantic.as_ref().is_some_and(|semantic| {
            let works: usize = semantic.axes.iter().map(|axis| axis.members.len()).sum();
            works >= crate::precompute::STARTER_GENRE_MIN_SEEDS
        })
    }
}

/// The reason of a title ranked up for sitting near the taste's seed works,
/// as a card shows it. The seeds are books finished, rated or held and open
/// wishes, so it names both. Shelves find such titles by it.
pub(crate) const SIMILAR_REASON: &str = "similar to your books and wishes";

/// What a book counts in a taste for being in the library, before anyone
/// finished or rated it: someone chose to buy it. Until this counted only
/// once the audio was downloaded, a library that had downloaded nothing
/// had no taste.
const HELD_BOOK_WEIGHT: f64 = 0.5;

/// How much one book counts in a taste: half a point for being in the
/// library (every title here is one an account or a branch holds, with
/// its audio or not), 3 more when finished and 2 more for a rating of four
/// stars or more (1 for three), times the book's multiplier in `weights`.
fn book_taste_weight(book: &TasteTitle, weights: &TasteWeights) -> f64 {
    let mut weight = HELD_BOOK_WEIGHT;
    if book.is_finished {
        weight += 3.0;
    }
    if let Some(r) = book.rating_overall {
        if r >= 4.0 {
            weight += 2.0;
        } else if r >= 3.0 {
            weight += 1.0;
        }
    }
    weight * taste_multiplier(weights, book)
}

/// How much each seed work of a taste counts when its axes are found: the
/// book's weight ([`book_taste_weight`]) plus what its listening adds.
///
/// # Arguments
///
/// * `books` - Books whose finishes and ratings shape the taste.
/// * `weights` - How much each book counts (see [`TasteWeights`]).
/// * `listening` - Listening rows; a work's strongest row adds its
///   engagement to the work. Rows are a position, not a count of
///   listens, so a second listen adds nothing either.
pub(crate) fn seed_weights(
    books: &[TasteTitle],
    weights: &TasteWeights,
    listening: &[ListeningSignal],
) -> std::collections::BTreeMap<String, f64> {
    let mut seeds: std::collections::BTreeMap<String, f64> = std::collections::BTreeMap::new();
    for book in books {
        let weight = book_taste_weight(book, weights);
        if weight > 0.0 {
            *seeds.entry(book.work_id.clone()).or_default() += weight;
        }
    }
    for (row, weight) in strongest_listens(listening, weights) {
        if let Some(work) = &row.work_id {
            *seeds.entry(work.clone()).or_default() += weight;
        }
    }
    seeds
}

/// The listening rows that count in a taste, each with what it counts:
/// its engagement times its multiplier in `weights`.
///
/// One work may have several rows: the same listen reported by two
/// integrations, or by two editions of the work. They are one listen, so
/// only a work's strongest row is kept (the first of equals). A row is a
/// position in a book and not a count of listens, so a second listen of
/// a finished book adds nothing either. Rows that count nothing are left
/// out; a row with no work is kept as it is.
fn strongest_listens<'a>(
    listening: &'a [ListeningSignal],
    weights: &TasteWeights,
) -> Vec<(&'a ListeningSignal, f64)> {
    let mut kept: Vec<(&ListeningSignal, f64)> = Vec::new();
    let mut at_work: HashMap<&str, usize> = HashMap::new();
    for row in listening {
        let weight = listening_engagement(row) * listening_multiplier(weights, row);
        if weight <= 0.0 {
            continue;
        }
        match row.work_id.as_deref().map(|work| at_work.entry(work)) {
            Some(std::collections::hash_map::Entry::Occupied(at)) => {
                if let Some(earlier) = kept.get_mut(*at.get()).filter(|kept| kept.1 < weight) {
                    *earlier = (row, weight);
                }
            }
            Some(std::collections::hash_map::Entry::Vacant(free)) => {
                free.insert(kept.len());
                kept.push((row, weight));
            }
            None => kept.push((row, weight)),
        }
    }
    kept
}

/// Accumulates liked people/categories, series affinity, and a seed embedding centroid.
async fn build_taste_profile(
    library: &LibraryStore,
    books: &[TasteTitle],
    weights: &TasteWeights,
    listening: &[ListeningSignal],
    opts: &RecommendOptions,
) -> Result<TasteProfile> {
    TasteProfile::from_scores(
        library,
        build_taste_scores(books, weights, listening),
        None,
        opts,
    )
    .await
}

/// Accumulates liked people/categories, series affinity and the seed works
/// of one taste.
///
/// # Arguments
///
/// * `books` - Books whose finishes, ratings and series shape the taste.
/// * `weights` - How much each book counts (see [`TasteWeights`]).
/// * `listening` - Listening rows that add to the liked authors and series.
pub(crate) fn build_taste_scores(
    books: &[TasteTitle],
    weights: &TasteWeights,
    listening: &[ListeningSignal],
) -> TasteScores {
    use crate::shelves::person_key;

    let mut liked_authors: HashMap<String, f64> = HashMap::new();
    let mut liked_narrators: HashMap<String, f64> = HashMap::new();
    let mut liked_categories: HashMap<String, f64> = HashMap::new();
    // Weight of the books with known genres, and of those for children.
    let (mut labelled, mut childrens) = (0.0_f64, 0.0_f64);
    let mut seed_work_ids: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut listening_engagement_by_uuid: HashMap<String, f64> = HashMap::new();
    let mut dramatisations = HeldDramatisations::default();
    let listens = strongest_listens(listening, weights);
    let listened: HashSet<&str> = listens
        .iter()
        .filter_map(|(row, _)| row.work_id.as_deref())
        .collect();

    for book in books {
        dramatisations.count(
            book,
            listened.contains(book.work_id.as_str()),
            taste_multiplier(weights, book),
        );
        let weight = book_taste_weight(book, weights);
        if weight <= 0.0 {
            continue;
        }
        seed_work_ids.insert(book.work_id.clone());
        if let Some(authors) = &book.authors {
            for a in split_tokens_display(authors) {
                *liked_authors.entry(person_key(&a)).or_default() += weight;
            }
        }
        if let Some(narrators) = &book.narrators {
            for n in named_narrators(narrators) {
                *liked_narrators.entry(person_key(&n)).or_default() += weight;
            }
        }
        if let Some(cats) = book.categories.as_ref().or(book.subjects.as_ref()) {
            for c in genre_tokens(cats) {
                *liked_categories.entry(c.to_lowercase()).or_default() += weight;
            }
            if !cats.trim().is_empty() {
                labelled += weight;
                if bookclerk_library::readership_of(cats)
                    == Some(bookclerk_library::Readership::Children)
                {
                    childrens += weight;
                }
            }
        }
    }

    for (row, weight) in listens {
        if let Some(wid) = &row.work_id {
            seed_work_ids.insert(wid.clone());
            listening_engagement_by_uuid.insert(wid.clone(), weight);
        }
        if let Some(authors) = &row.authors {
            for a in split_tokens_display(authors) {
                *liked_authors.entry(person_key(&a)).or_default() += weight;
            }
        }
    }

    let series_affinity = build_series_affinity(books, listening, &listening_engagement_by_uuid);
    TasteScores {
        liked_authors,
        liked_narrators,
        liked_categories,
        childrens_share: (labelled > 0.0).then(|| childrens / labelled),
        series_affinity,
        dramatisations,
        seed_work_ids,
    }
}

/// Scores a candidate against liked people, series completion, and embedding similarity.
///
/// `person_share` scales the liked author and narrator points by the
/// candidate's fit ([`TasteSimilarity::person_share`]); `None` gives them
/// in full.
fn score_work_against_taste(
    authors: Option<&str>,
    narrators: Option<&str>,
    series: Option<&str>,
    series_index: Option<&str>,
    profile: &TasteProfile,
    similar: Option<SimilarityBoost>,
    person_share: Option<f64>,
) -> (f64, Vec<String>, Vec<String>) {
    use crate::shelves::person_key;

    // Unknown fit (no axes, or no vector) is neutral: full points.
    let person_share = person_share.unwrap_or(1.0);
    let mut score = 1.0;
    let mut reasons = Vec::new();
    let mut categories = Vec::new();

    if let Some(authors) = authors {
        let mut strongest = 0.0_f64;
        for a in split_tokens_display(authors) {
            let key = person_key(&a);
            if let Some(w) = profile.liked_authors.get(&key) {
                strongest = strongest.max(*w);
                reasons.push(format!("matches liked author ({a})"));
                push_shelf_category(&mut categories, "author");
            }
        }
        score += liked_person_points(strongest, AUTHOR_POINTS_MAX) * person_share;
    }
    if let Some(narrators) = narrators {
        let mut strongest = 0.0_f64;
        for n in split_tokens_display(narrators) {
            let key = person_key(&n);
            if let Some(w) = profile.liked_narrators.get(&key) {
                strongest = strongest.max(*w);
                reasons.push(format!("matches liked narrator ({n})"));
                push_shelf_category(&mut categories, "narrator");
            }
        }
        score += liked_person_points(strongest, NARRATOR_POINTS_MAX) * person_share;
    }

    apply_series_completion_score(
        &series.map(str::to_string),
        series_index,
        &profile.series_affinity,
        &mut score,
        &mut reasons,
        &mut categories,
    );

    if let Some(similar) = similar {
        score += similar.score;
        reasons.push(String::from(SIMILAR_REASON));
        push_shelf_category(&mut categories, "similar_taste");
    }

    (score, reasons, categories)
}

/// Most points a liked author adds to a candidate, however many of the
/// author's books the taste holds. A book's closeness to the taste adds
/// up to 6, so a liked name helps a candidate without deciding the row.
pub(crate) const AUTHOR_POINTS_MAX: f64 = 3.0;

/// Most points a liked narrator adds to a candidate.
pub(crate) const NARRATOR_POINTS_MAX: f64 = 2.0;

/// The taste weight at which a liked person's points reach 63% of their
/// most: about one finished book (3).
const LIKED_PERSON_SCALE: f64 = 3.0;

/// The points a liked person of taste weight `weight` adds, up to `most`.
///
/// The points saturate: a person's first books count most and a long run
/// of one author's books adds little more, so one author cannot fill a
/// shelf. Only the strongest liked author (or narrator) of a candidate
/// counts, so co-authors do not add up.
///
/// # Arguments
///
/// * `weight` - The person's summed taste weight; 0 or less adds nothing.
/// * `most` - The points the person can add at most.
#[must_use]
pub(crate) fn liked_person_points(weight: f64, most: f64) -> f64 {
    if weight <= 0.0 {
        return 0.0;
    }
    most * (1.0 - (-weight / LIKED_PERSON_SCALE).exp())
}

/// Fit to a taste's axes at which a liked person's points are given in
/// full: a book as close to an axis as the axis's own books.
const AXIS_FULL_FIT: f32 = 1.0;

/// The share of a liked person's points a candidate of axis fit `fit`
/// gets: none at or below [`AXIS_MIN_FIT`], rising evenly to all at
/// [`AXIS_FULL_FIT`].
///
/// A liked author's book of a kind the taste does not hold still fits a
/// little, and full points lifted it past better fits by other authors.
/// Tying the points to the fit keeps a liked name a help for the kinds
/// the taste holds. A next book of a liked series keeps its own series
/// points, which this does not touch.
#[must_use]
pub(crate) fn liked_person_share(fit: f32) -> f64 {
    f64::from(((fit - AXIS_MIN_FIT) / (AXIS_FULL_FIT - AXIS_MIN_FIT)).clamp(0.0, 1.0))
}

/// A text against a taste's axes: its fit to the taste, its cosine to the
/// closest axis, and the interest it ranks by.
type AxisFitOf = (f32, f32, Option<RowInterest>);

/// `fit`, of a book against `semantic`, as a ranking uses it; `None` when
/// the book was measured on no axis.
fn axis_fit(semantic: &SemanticProfile, fit: &BookFit) -> Option<AxisFitOf> {
    let interest = fit
        .best_axis()
        .and_then(|at| Some(semantic.axes.get(at)?.row_interest(at)));
    Some((fit.aggregate, fit.nearest()?, interest))
}

/// What a text's closeness to a taste's seed works adds to its score.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SimilarityBoost {
    /// Points added to the score.
    score: f64,
    /// Cosine similarity between the text's vector and the seed centroid,
    /// or the axis the text fits best when the taste has axes.
    similarity: f32,
    /// The interest the text ranks by, for a taste with axes.
    interest: Option<RowInterest>,
}

/// Least cosine similarity a hash vector needs to count as similar.
const STAND_IN_MIN_SIMILARITY: f32 = 0.15;

/// Points per unit of cosine similarity between hash vectors.
const STAND_IN_SIMILARITY_WEIGHT: f64 = 12.0;

/// Least fit to a taste's axes ([`crate::taste_axes::taste_fit`]) for a
/// text to count as similar: a quarter of the way from a book that does
/// not fit to an axis's own.
const AXIS_MIN_FIT: f32 = 0.25;

/// Points for a text that lands as close to an axis as the axis's own
/// books, on the taste's strongest axis.
const AXIS_FIT_WEIGHT: f64 = 6.0;

/// Longest one ranking spends embedding texts that have no stored vector;
/// the rest are ranked without similarity and embedded by a later ranking.
const TEXT_EMBED_BUDGET: std::time::Duration = std::time::Duration::from_secs(45);

/// How close each text of one ranking is to a taste's seed works.
///
/// A taste with a profile ([`crate::taste_profile`]) is measured against
/// every axis of the profile: each axis carries the scale stored with it,
/// an axis of wishes or finished books counts for more than one of books
/// only in the library, and a text scores by the axis it fits best
/// ([`crate::taste_axes::taste_fit`]). Nothing of that depends on the
/// other texts of the ranking: a text's fit is the same in a ranking of
/// ten as in one of a thousand, and the same the radar and the search
/// read.
///
/// A taste **without axes** in a model's space (no embedded seed work,
/// one, or a few that are not alike enough to be an interest) gets no
/// similarity points at all. A model's vectors all point roughly the same
/// way, so a cosine to one book or to a centroid means nothing without a
/// scale, the scale differs from model to model, and such a taste has no
/// works to take one from. Until this was so, these texts were judged
/// against the other texts of the same ranking, which made a book's
/// score depend on what else was ranked with it. Such a taste is still
/// served: its liked authors, narrators, series and genres score as
/// always, its books and wishes are what the stores are asked about
/// (which is where books like its one book come from), and the rest is
/// general discovery. An interest is measured once two works share one.
///
/// The stand-in's hash vectors are near zero unless texts share words,
/// so a fixed threshold on the cosine to the seed centroid is a scale of
/// its own; it does not depend on the ranking either.
struct TasteSimilarity {
    /// How each text fits the taste's axes, by [`text_hash`]; empty for a
    /// taste without axes.
    fits: HashMap<String, AxisFitOf>,
    /// The same, by work id, for works on one of the taste's axes: such a
    /// work is measured by its own stored vector against the axis without
    /// itself ([`SemanticProfile::fit_known`]), as the radar measures it,
    /// never by its store text against an axis it is part of. `None` when
    /// its vector is not the one its axis was built with, which is no fit
    /// until the profile is built again. A member with no stored vector is
    /// not here, and is measured by its text.
    known: HashMap<String, Option<AxisFitOf>>,
    /// The stand-in's similarity to the seed centroid by [`text_hash`]; a
    /// text without a vector has none. Empty in a model's space.
    similarities: HashMap<String, f32>,
    /// Every text's model vector by [`text_hash`], kept to measure texts
    /// against the wishes ([`Self::with_wishes`]); empty for the stand-in,
    /// whose hash vectors say little about what a book is like.
    vectors: HashMap<String, Vec<f32>>,
    /// The model vectors of the wished works cards are measured against,
    /// `(work id, vector)`, in the order the wishes were given.
    wishes: Vec<(String, Vec<f32>)>,
    /// Hashes of the texts measured without a vector: they rank without
    /// similarity until one is stored. Empty when nothing is measured by
    /// vectors (similarity is off, or the taste has nothing to compare
    /// with).
    missing: Vec<String>,
}

impl TasteSimilarity {
    /// No text is similar: similarity is off, or the taste has no centroid.
    fn none() -> Self {
        Self {
            fits: HashMap::new(),
            known: HashMap::new(),
            similarities: HashMap::new(),
            vectors: HashMap::new(),
            wishes: Vec::new(),
            missing: Vec::new(),
        }
    }

    /// Reads the model vectors of the wished works `wishes`, so each text
    /// can be measured against them ([`Self::wish_fits_of`]). Nothing is
    /// read when no text has a model vector, and a work with no vector of
    /// the space is left out.
    ///
    /// # Arguments
    ///
    /// * `library` - The library store.
    /// * `space` - The space the texts were measured in.
    /// * `wishes` - Work ids of the subject's wishes, in shelf order.
    ///
    /// # Errors
    ///
    /// Returns the library read error.
    async fn with_wishes(
        mut self,
        library: &LibraryStore,
        space: &bookclerk_library::VectorSpace,
        wishes: &[String],
    ) -> Result<Self> {
        if self.vectors.is_empty() || wishes.is_empty() {
            return Ok(self);
        }
        let stored = library
            .vectors(bookclerk_library::VECTOR_KIND_WORK, space, wishes)
            .await?;
        let mut seen = HashSet::new();
        self.wishes = wishes
            .iter()
            .filter(|work| seen.insert(work.as_str()))
            .filter_map(|work| {
                let vector = crate::embed::bytes_to_vector(stored.get(work)?);
                Some((work.clone(), vector))
            })
            .collect();
        Ok(self)
    }

    /// How close `text` is by meaning to each wished work read by
    /// [`Self::with_wishes`]: `(work id, cosine)` in wish order, empty
    /// when the text has no model vector. A vector of another length is
    /// not compared.
    fn wish_fits_of(&self, text: &str) -> Vec<(String, f32)> {
        if self.wishes.is_empty() {
            return Vec::new();
        }
        let Some(vector) = self.vectors.get(&text_hash(text)) else {
            return Vec::new();
        };
        self.wishes
            .iter()
            .filter(|(_, wish)| wish.len() == vector.len())
            .map(|(work, wish)| (work.clone(), cosine(wish, vector)))
            .collect()
    }

    /// The similarities of `texts` to `profile`'s seed centroid, in the
    /// space `opts` names. Texts with no stored vector are embedded and
    /// stored when `opts` carries an embedder of that space.
    ///
    /// # Arguments
    ///
    /// * `works` - The works the texts are of, where known (a wished
    ///   title's work, say): those on one of the profile's axes are
    ///   measured by their own stored vector instead of their text.
    ///
    /// # Errors
    ///
    /// Returns the library error.
    async fn load(
        library: &LibraryStore,
        profile: &TasteProfile,
        opts: &RecommendOptions,
        texts: &[String],
        works: &[String],
    ) -> Result<Self> {
        if !opts.embeddings_enabled
            || (profile.seed_centroid.is_none() && profile.semantic.is_none())
        {
            return Ok(Self::none());
        }
        let space = &opts.vectors.space;
        let deadline = std::time::Instant::now() + TEXT_EMBED_BUDGET;
        let vectors = match &opts.vectors.embedder {
            Some(shared) => {
                let mut embedder = shared.lock().await;
                text_vectors(
                    library,
                    space,
                    Some(embedder.as_mut()),
                    texts,
                    Some(deadline),
                )
                .await?
            }
            None => text_vectors(library, space, None, texts, None).await?,
        };
        let missing: Vec<String> = texts
            .iter()
            .map(|text| text_hash(text))
            .filter(|hash| !vectors.contains_key(hash))
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        let stand_in = is_stand_in(space);
        if let Some(semantic) = profile.semantic.as_ref().filter(|_| !stand_in) {
            let fits = vectors
                .iter()
                .filter_map(|(hash, vector)| {
                    // A vector the profile cannot be compared with has no
                    // fit, which is not a fit of nothing.
                    let fit = semantic.fit(space, vector).ok()?;
                    Some((hash.clone(), axis_fit(semantic, &fit)?))
                })
                .collect();
            let members: Vec<String> = works
                .iter()
                .filter(|id| {
                    semantic
                        .axes
                        .iter()
                        .any(|axis| axis.members.iter().any(|m| &m.work_id == *id))
                })
                .cloned()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            let stored = if members.is_empty() {
                HashMap::new()
            } else {
                library
                    .vectors(bookclerk_library::VECTOR_KIND_WORK, space, &members)
                    .await?
            };
            let known = members
                .into_iter()
                .filter_map(|id| {
                    let vector = crate::embed::bytes_to_vector(stored.get(&id)?);
                    let fit = semantic
                        .fit_known(space, &vector, &id)
                        .ok()
                        .and_then(|fit| axis_fit(semantic, &fit));
                    Some((id, fit))
                })
                .collect();
            return Ok(Self {
                fits,
                known,
                similarities: HashMap::new(),
                vectors,
                wishes: Vec::new(),
                missing,
            });
        }
        // A model's space and no axes: nothing to measure a cosine by.
        // The texts were still embedded above, for the ranking that
        // follows the taste's first axis.
        let Some(centroid) = profile.seed_centroid.as_deref().filter(|_| stand_in) else {
            return Ok(Self::none());
        };
        let similarities: HashMap<String, f32> = vectors
            .into_iter()
            .filter(|(_, vector)| vector.len() == centroid.len())
            .map(|(hash, vector)| (hash, cosine(centroid, &vector)))
            .collect();
        Ok(Self {
            fits: HashMap::new(),
            known: HashMap::new(),
            similarities,
            vectors: HashMap::new(),
            wishes: Vec::new(),
            missing,
        })
    }

    /// The axis fit of `text`, of work `work` when known: a work on one of
    /// the taste's axes answers by its own vector (`Some(None)` when it has
    /// no fit), any other text by its text's.
    fn fit_of(&self, text: &str, work: Option<&str>) -> Option<Option<AxisFitOf>> {
        if let Some(known) = work.and_then(|work| self.known.get(work)) {
            return Some(*known);
        }
        self.fits.get(&text_hash(text)).map(|fit| Some(*fit))
    }

    /// The share of liked-person points `text` gets from its fit to the
    /// taste's axes ([`liked_person_share`]); `None` when the taste has no
    /// axes or the text no vector, which gives them in full.
    #[cfg(test)]
    fn person_share(&self, text: &str) -> Option<f64> {
        self.person_share_of(text, None)
    }

    /// The liked-person share of `text`, the store text of work `work`
    /// when known. A work on an axis that has no fit until the profile is
    /// built again gets the points in full, as a text with no vector does.
    fn person_share_of(&self, text: &str, work: Option<&str>) -> Option<f64> {
        self.fit_of(text, work)
            .flatten()
            .map(|(fit, ..)| liked_person_share(fit))
    }

    /// What `text`'s similarity adds to its score, when it counts as
    /// similar.
    #[cfg(test)]
    fn boost(&self, text: &str) -> Option<SimilarityBoost> {
        self.boost_of(text, None)
    }

    /// The similarity boost of `text`, the store text of work `work` when
    /// known.
    fn boost_of(&self, text: &str, work: Option<&str>) -> Option<SimilarityBoost> {
        if let Some(found) = self.fit_of(text, work) {
            let (fit, similarity, interest) = found?;
            return (fit > AXIS_MIN_FIT).then(|| SimilarityBoost {
                score: f64::from(fit) * AXIS_FIT_WEIGHT,
                similarity,
                interest,
            });
        }
        // Only the stand-in has these.
        let similarity = *self.similarities.get(&text_hash(text))?;
        (similarity > STAND_IN_MIN_SIMILARITY).then(|| SimilarityBoost {
            score: f64::from(similarity) * STAND_IN_SIMILARITY_WEIGHT,
            similarity,
            interest: None,
        })
    }
}

/// The text embedded for a storefront candidate.
pub(crate) fn candidate_text(candidate: &crate::candidates::StorefrontCandidate) -> String {
    embed_text(&EmbedFields {
        title: &candidate.title,
        authors: candidate.authors.as_deref(),
        series: candidate.series.as_deref(),
        genres: candidate.categories.as_deref(),
        description: candidate.description.as_deref(),
    })
}

/// The text embedded for a wishlist entry.
fn queue_entry_text(entry: &bookclerk_library::GlobalQueueEntry) -> String {
    embed_text(&EmbedFields {
        title: &entry.title,
        authors: entry.authors.as_deref(),
        series: entry.series.as_deref(),
        genres: entry.genres.as_deref(),
        description: entry.description.as_deref(),
    })
}

/// Seeds trusted storefront purchase URLs, then looks up remaining hints live.
async fn attach_purchase_hints(
    recs: &mut [Recommendation],
    registry: &SourceRegistry,
    opts: &RecommendOptions,
) {
    for rec in recs.iter_mut() {
        // Seed every known storefront edition so the card can price them at view time.
        let mut editions = rec.store_editions.clone();
        if let (Some(source), Some(pid)) = (
            rec.candidate_source.as_deref(),
            rec.candidate_product_id.as_deref(),
        ) {
            push_edition(&mut editions, StoreEdition::of_candidate(source, pid));
        }
        rec.store_editions = editions.clone();

        for ed in &editions {
            // Align with resolve_purchase_hints: only Audible is a trusted URL
            // seed. Libro ISBN≠membership (404s); Chirp/GA need title-matched
            // live purchase_hint verification before advertising a link.
            if !seed_source_is_trusted(&ed.source) {
                continue;
            }
            if let Some(hint) = seed_purchase_hint(
                &ed.source,
                &ed.product_id,
                Some(rec.title.clone()),
                &opts.region,
            ) {
                if !rec.purchase_hints.iter().any(|h| {
                    h.source.eq_ignore_ascii_case(&hint.source)
                        && h.product_id.eq_ignore_ascii_case(&hint.product_id)
                }) {
                    rec.purchase_hints.push(hint);
                }
            }
        }

        if rec.purchase_hints.is_empty() {
            match purchase_hints_for(
                registry,
                &rec.title,
                rec.authors.as_deref(),
                rec.asin.as_deref(),
                rec.isbn.as_deref(),
                &opts.region,
            )
            .await
            {
                Ok(hints) => rec.purchase_hints = hints,
                Err(err) => tracing::debug!(error = %err, "purchase hint lookup failed"),
            }
        }
    }
}

/// The keys of `queue`'s entries the household library satisfies: it holds
/// the entry's work in the kind of recording the entry's wishes name
/// ([`bookclerk_library::wish_satisfied`]), or in any recording for an
/// entry naming none. Every wish names its work, so no title or identifier
/// is compared here, and the whole queue is asked about in one chunked
/// read rather than one per wish.
///
/// # Returns
///
/// The satisfied entries' keys ([`GlobalQueueEntry::entry_key`]).
///
/// # Errors
///
/// Returns the library read error.
pub(crate) async fn satisfied_queue_entries(
    library: &LibraryStore,
    queue: &[GlobalQueueEntry],
) -> Result<std::collections::BTreeSet<String>> {
    let works: Vec<String> = queue.iter().map(|entry| entry.work_id.clone()).collect();
    let held = library.held_tracks(&works).await?;
    Ok(queue
        .iter()
        .filter(|entry| {
            held.get(&entry.work_id)
                .is_some_and(|tracks| tracks.satisfy(entry.recording.as_ref()))
        })
        .map(GlobalQueueEntry::entry_key)
        .collect())
}

/// Drops storefront candidates for a work the household library holds.
///
/// The ASIN / ISBN / product sets catch the exact editions the library
/// holds; another edition of an owned book (a different narrator, store or
/// ASIN) has none of those ids. A candidate read from the shared listing
/// pool carries the work its listing resolved into; any other candidate is
/// placed by the library's resolver as it would a scanned listing (shared
/// identifiers, then the work's identifiers, then the work-level
/// title-and-author match). A candidate whose work has a held title is
/// dropped. A sequel that shares
/// its series' name is its own work and stays. Whether the works are held
/// is read for all of them at once ([`LibraryStore::held_works`]).
///
/// # Arguments
///
/// * `library` - Library store whose works and holdings decide.
/// * `candidates` - Storefront candidates, already free of owned ids.
///
/// # Returns
///
/// The candidates whose work the library does not hold, in their order,
/// each carrying the work it was placed in (`work_id`) when it has one.
///
/// # Errors
///
/// Returns the library read error.
pub(crate) async fn retain_unowned_works(
    library: &LibraryStore,
    candidates: Vec<crate::candidates::StorefrontCandidate>,
) -> Result<Vec<crate::candidates::StorefrontCandidate>> {
    if candidates.is_empty() {
        return Ok(candidates);
    }
    // Each candidate's work: a candidate read from the listing pool already
    // knows it; only a live store hit is resolved here, one at a time.
    let mut placed = Vec::with_capacity(candidates.len());
    for c in candidates {
        let work_id = match (&c.work_id, c.title.trim().is_empty()) {
            (Some(work_id), _) => Some(work_id.clone()),
            (None, true) => None,
            (None, false) => {
                let query = bookclerk_library::TitleQuery {
                    title: &c.title,
                    authors: c.authors.as_deref(),
                    asin: c.asin.as_deref(),
                    isbn: c.isbn.as_deref(),
                    series: c.series.as_deref(),
                    series_index: c.series_index.as_deref(),
                };
                library.work_for(&query).await?
            }
        };
        // A dramatisation marked in square brackets is a work of its own to
        // the resolver, so the book it adapts is looked up by its title.
        let adapted = match bookclerk_resolve::labels::strip_dramatisation_note(&c.title) {
            Some(title) => {
                let query = bookclerk_library::TitleQuery {
                    title,
                    authors: c.authors.as_deref(),
                    asin: None,
                    isbn: None,
                    series: c.series.as_deref(),
                    series_index: c.series_index.as_deref(),
                };
                library.work_for(&query).await?
            }
            None => None,
        };
        placed.push((c, work_id, adapted));
    }
    // Which of those works the library holds, in one chunked read rather
    // than one per work: a page of candidates is a few hundred works.
    let works: Vec<String> = placed
        .iter()
        .flat_map(|(_, work_id, adapted)| [work_id, adapted])
        .flatten()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    let held = library.held_works(&works).await?;
    Ok(placed
        .into_iter()
        .filter(|(_, work_id, adapted)| {
            ![work_id, adapted]
                .into_iter()
                .flatten()
                .any(|work| held.contains(work))
        })
        .map(|(mut c, work_id, _)| {
            // A live hit keeps the work it resolved to, so the ranking
            // makes one card per work without comparing titles.
            c.work_id = work_id;
            c
        })
        .collect())
}

/// `discover_language` in a person's preferences when they chose every
/// language.
const EVERY_LANGUAGE: &str = "__all__";

/// The languages a person's shelves suggest titles in, and the ones an
/// author's or narrator's page lists first ([`crate::subject_languages`]).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShelfLanguages {
    /// Every language: the person chose "All languages".
    Every,
    /// These normalized codes (`en`, `es`, …) alone.
    Only(std::collections::BTreeSet<String>),
}

impl Default for ShelfLanguages {
    /// No language named yet.
    fn default() -> Self {
        Self::Only(std::collections::BTreeSet::new())
    }
}

impl ShelfLanguages {
    /// The languages a stored preference names.
    ///
    /// # Arguments
    ///
    /// * `preference` - `discover_language` as stored.
    ///
    /// # Returns
    ///
    /// `None` when the person chose no language (the browser default), or
    /// one [`bookclerk_source::normalize_language`] does not know: the
    /// languages then come from their books ([`reader_languages`]).
    pub(crate) fn of_preference(preference: Option<&str>) -> Option<Self> {
        let preference = preference?.trim();
        if preference == EVERY_LANGUAGE {
            return Some(Self::Every);
        }
        bookclerk_source::normalize_language(preference)
            .map(|code| Self::Only(std::collections::BTreeSet::from([code])))
    }

    /// The languages named; `None` when every language will do.
    #[must_use]
    pub fn named(&self) -> Option<&std::collections::BTreeSet<String>> {
        match self {
            Self::Every => None,
            Self::Only(codes) => Some(codes).filter(|codes| !codes.is_empty()),
        }
    }

    /// Whether a title in the language `code` (normalized) may be suggested.
    pub(crate) fn allows(&self, code: &str) -> bool {
        match self {
            Self::Every => true,
            Self::Only(codes) => codes.contains(code),
        }
    }

    /// The language that puts a title outside these.
    ///
    /// # Arguments
    ///
    /// * `language` - The title's language as a store or the library names
    ///   it (`English`, `en-US`, `spa`).
    ///
    /// # Returns
    ///
    /// The normalized code of a language that is not one of these. `None`
    /// for a title in one of them, or whose language is missing or one
    /// [`crate::normalize_language`] does not know: such a title is never
    /// treated as foreign.
    #[must_use]
    pub fn other_language(&self, language: Option<&str>) -> Option<String> {
        language
            .and_then(bookclerk_source::normalize_language)
            .filter(|code| !self.allows(code))
    }
}

/// The share of the books that shape a taste a language needs before owning
/// books in it, none of them finished or liked, says the reader listens in
/// it. One edition among many (a title that came with a subscription, a
/// gift) says nothing about the reader.
const READER_LANGUAGE_MIN_SHARE: f64 = 0.1;

/// The languages a taste listens in.
///
/// A language counts when the reader finished a book in it or rated one
/// three stars or more, or when at least [`READER_LANGUAGE_MIN_SHARE`] of
/// the books are in it: of the reader's own, or of every book of the taste
/// at its weight. The language most of the taste is in always counts. A
/// household book blended into the taste of one person
/// (listed in `weights`) counts in the shares only, since someone else
/// finished or rated it. With no known language at all, the answer is the
/// default preferred language
/// ([`bookclerk_source::default_preferred_language`]).
///
/// # Arguments
///
/// * `books` - The books the ranking's taste comes from.
/// * `weights` - How much each book counts (see [`TasteWeights`]).
/// * `listening` - The taste's listening rows; a finished one counts as
///   finishing its book.
///
/// # Returns
///
/// [`ShelfLanguages::Only`] of at least one language.
pub(crate) fn reader_languages(
    books: &[TasteTitle],
    weights: &TasteWeights,
    listening: &[ListeningSignal],
) -> ShelfLanguages {
    let finished: HashSet<&str> = listening
        .iter()
        .filter(|row| row.is_finished)
        .filter_map(|row| row.work_id.as_deref())
        .collect();
    let mut languages = std::collections::BTreeSet::new();
    let mut own: HashMap<String, f64> = HashMap::new();
    let mut all: HashMap<String, f64> = HashMap::new();
    for book in books {
        let Some(code) = book
            .language
            .as_deref()
            .and_then(bookclerk_source::normalize_language)
        else {
            continue;
        };
        *all.entry(code.clone()).or_default() += taste_multiplier(weights, book);
        if weights.contains_key(&book.work_id) {
            continue;
        }
        *own.entry(code.clone()).or_default() += 1.0;
        if book.is_finished
            || book.rating_overall.is_some_and(|rating| rating >= 3.0)
            || finished.contains(book.work_id.as_str())
        {
            languages.insert(code);
        }
    }
    for counts in [&own, &all] {
        // Sums of fractional weights round, so a share a hair under still counts.
        let least = counts.values().sum::<f64>() * READER_LANGUAGE_MIN_SHARE * (1.0 - 1e-9);
        languages.extend(
            counts
                .iter()
                .filter(|(_, count)| **count >= least)
                .map(|(code, _)| code.clone()),
        );
    }
    // With very many languages none may reach the share.
    let most = all.values().copied().fold(0.0, f64::max);
    languages.extend(
        all.into_iter()
            .filter(|(_, count)| *count >= most)
            .map(|(code, _)| code),
    );
    if languages.is_empty() {
        languages.insert(bookclerk_source::default_preferred_language().to_owned());
    }
    ShelfLanguages::Only(languages)
}

/// Drops candidates in a language the person's shelves are not in.
///
/// A candidate whose language the store did not give (or gave in a form
/// [`bookclerk_source::normalize_language`] does not know) is kept, so a
/// store that leaves the language out loses no titles.
///
/// # Arguments
///
/// * `candidates` - Storefront candidates, in rank order.
/// * `languages` - The languages the person's shelves are in.
///
/// # Returns
///
/// The candidates `languages` allows or of unknown language, in order.
pub(crate) fn retain_reader_languages(
    mut candidates: Vec<crate::candidates::StorefrontCandidate>,
    languages: &ShelfLanguages,
) -> Vec<crate::candidates::StorefrontCandidate> {
    candidates.retain(|c| languages.other_language(c.language.as_deref()).is_none());
    candidates
}

/// How the library's data model relates two cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardRelation {
    /// Different works, or nothing ties them together.
    Unrelated,
    /// One work in two different recordings (a narration and a full-cast
    /// dramatisation, or two narrators): one card, but their prices are for
    /// different things, so only the owning card's are shown.
    SameWork,
    /// The same recording: one expression, or editions that share an ISBN
    /// or ASIN. Other stores' listings of it are more places to buy it.
    SameRecording,
}

/// How `a` and `b` relate, from the data model's work and expression and
/// from shared ISBNs and ASINs only. Titles and authors are never compared:
/// the library's resolver has already placed every pooled listing and every
/// wish in a work, and a store hit it could not place stays its own card.
///
/// # Arguments
///
/// * `a` - One card.
/// * `b` - The other card.
fn card_relation(a: &Recommendation, b: &Recommendation) -> CardRelation {
    let work = |r: &Recommendation| r.work_id.clone().filter(|w| !w.trim().is_empty());
    let expression = |r: &Recommendation| r.expression_id.clone().filter(|x| !x.trim().is_empty());
    let same_work = match (work(a), work(b)) {
        (Some(wa), Some(wb)) => Some(wa == wb),
        _ => None,
    };
    if same_work == Some(false) {
        return CardRelation::Unrelated;
    }
    let same_recording = match (expression(a), expression(b)) {
        (Some(xa), Some(xb)) => Some(xa == xb),
        _ => same_edition_identifiers(
            a.asin.as_deref(),
            a.isbn.as_deref(),
            b.asin.as_deref(),
            b.isbn.as_deref(),
        ),
    };
    match (same_recording, same_work) {
        (Some(true), _) => CardRelation::SameRecording,
        (_, Some(true)) => CardRelation::SameWork,
        _ => CardRelation::Unrelated,
    }
}

/// Whether `challenger` should own a card instead of `holder`: a wish
/// always owns its work's card (it names the edition someone asked for);
/// between two store cards, one that does not yield does
/// ([`Recommendation::yields`]), then the higher score.
fn takes_card_from(challenger: &Recommendation, holder: &Recommendation) -> bool {
    match (challenger.from_request, holder.from_request) {
        (true, false) => true,
        (false, true) => false,
        _ if challenger.yields != holder.yields => holder.yields,
        _ => challenger.score > holder.score,
    }
}

/// Folds a store listing of the same recording into a wish's card.
///
/// The wish describes the edition someone asked for, so every field it has
/// stays; the listing only fills blanks, and adds its store edition and
/// price as another place to buy the same recording.
///
/// # Arguments
///
/// * `wish` - The wish's card.
/// * `listing` - A store card for the same recording.
fn fold_recording_into_wish(wish: &mut Recommendation, listing: Recommendation) {
    for ed in listing.store_editions {
        push_edition(&mut wish.store_editions, ed);
    }
    if let (Some(s), Some(p)) = (
        listing.candidate_source.as_deref(),
        listing.candidate_product_id.as_deref(),
    ) {
        push_edition(&mut wish.store_editions, StoreEdition::of_candidate(s, p));
    }
    for hint in listing.purchase_hints {
        if !wish.purchase_hints.iter().any(|h| {
            h.source.eq_ignore_ascii_case(&hint.source)
                && h.product_id.eq_ignore_ascii_case(&hint.product_id)
        }) {
            wish.purchase_hints.push(hint);
        }
    }
    let fill = |slot: &mut Option<String>, value: Option<String>| {
        if slot.as_deref().is_none_or(|v| v.trim().is_empty()) {
            *slot = value.filter(|v| !v.trim().is_empty());
        }
    };
    fill(&mut wish.authors, listing.authors);
    fill(&mut wish.narrators, listing.narrators);
    fill(&mut wish.series, listing.series);
    fill(&mut wish.series_index, listing.series_index);
    fill(&mut wish.cover_url, listing.cover_url);
    fill(&mut wish.subtitle, listing.subtitle);
    fill(&mut wish.description, listing.description);
    fill(&mut wish.publisher, listing.publisher);
    fill(&mut wish.published_at, listing.published_at);
    fill(&mut wish.genres, listing.genres);
    fill(&mut wish.language, listing.language);
    if wish.length_minutes.is_none() {
        wish.length_minutes = listing.length_minutes;
    }
    if wish.expression_id.is_none() {
        wish.expression_id = listing.expression_id;
    }
    absorb_signals(
        wish,
        listing.score,
        listing.reasons,
        listing.categories,
        listing.seed_title,
        listing.seed_categories,
        listing.starter_genre,
    );
}

/// Folds a card for another recording of the same work into `owner`.
///
/// The owner keeps its edition, text and prices: the other recording's
/// cover, narrators, length and price describe something else. What the
/// other card says about the reader's taste (score, reasons, shelf tags,
/// seed) still counts toward the work.
///
/// # Arguments
///
/// * `owner` - The card that stays.
/// * `other` - A card for another recording of the owner's work.
fn fold_other_recording(owner: &mut Recommendation, other: Recommendation) {
    if other.from_request {
        owner.from_request = true;
        let folded = other
            .request_uuid
            .into_iter()
            .chain(other.folded_request_uuids);
        for uuid in folded {
            if owner.request_uuid.is_none() {
                owner.request_uuid = Some(uuid);
            } else if owner.request_uuid.as_deref() != Some(uuid.as_str())
                && !owner.folded_request_uuids.contains(&uuid)
            {
                owner.folded_request_uuids.push(uuid);
            }
        }
    }
    for wisher in other.wishers {
        bookclerk_library::push_queue_wisher(&mut owner.wishers, wisher);
    }
    owner.wish_count = owner.wish_count.max(other.wish_count);
    // One recording that belongs on the shelves is enough for the work.
    owner.off_taste &= other.off_taste;
    owner.passed_over &= other.passed_over;
    owner.yields &= other.yields;
    absorb_signals(
        owner,
        other.score,
        other.reasons,
        other.categories,
        other.seed_title,
        other.seed_categories,
        other.starter_genre,
    );
}

/// Adds another card's taste signals for the same work to `card`: the
/// better score, every reason and shelf tag once, and the seed and starter
/// genre when the card has none.
fn absorb_signals(
    card: &mut Recommendation,
    score: f64,
    reasons: Vec<String>,
    categories: Vec<String>,
    seed_title: Option<String>,
    seed_categories: Option<String>,
    starter_genre: Option<String>,
) {
    card.score = card.score.max(score);
    for reason in reasons {
        if !card.reasons.iter().any(|r| r == &reason) {
            card.reasons.push(reason);
        }
    }
    for cat in categories {
        push_shelf_category(&mut card.categories, &cat);
    }
    if card.seed_title.is_none() {
        card.seed_title = seed_title;
    }
    if card.seed_categories.is_none() {
        card.seed_categories = seed_categories;
    }
    if card.starter_genre.is_none() {
        card.starter_genre = starter_genre;
    }
}

/// The card a store's listed candidate reads as before it is scored: its
/// text, its store edition and the catalog's list price.
///
/// The price the catalog listed when the candidate was fetched (its store
/// text, or its minor units and currency when the store gave no text)
/// shows on the card at once, as the store's list price, until the live lookup
/// refreshes it. Only Audible is linked from its id without a live check
/// (see `resolve_purchase_hints`); the others carry the price alone and get
/// their link from the live lookup.
///
/// # Arguments
///
/// * `c` - The candidate.
/// * `region` - The marketplace links are made for.
///
/// # Returns
///
/// A card with no score, reasons, shelf categories or taste points, and
/// its `work_key` set.
pub(crate) fn listed_card(
    c: crate::candidates::StorefrontCandidate,
    region: &str,
) -> Recommendation {
    let mut store_editions = c.store_editions;
    let linked = crate::linked::linked_store_edition(&c.source, &c.product_id);
    // A linked library's card names the store edition it sells; this
    // install may run no plugin for that store, so the card links to the
    // store page the library gave and shows the price it quoted.
    push_edition(
        &mut store_editions,
        StoreEdition::of_candidate(&c.source, &c.product_id),
    );
    let mut purchase_hints = Vec::new();
    let label = c.price_label.clone().filter(|s| !s.is_empty());
    if let Some((store, product)) = linked {
        let url = c
            .store_url
            .clone()
            .filter(|url| bookclerk_node_proto::is_linked_url(url));
        let priced = label.is_some() || (c.price_cents.is_some() && c.currency.is_some());
        if url.is_some() || priced {
            let mut hint = PurchaseHint::link(store, product, Some(c.title.clone()), url);
            hint.price_cents = c.price_cents;
            hint.list_price_cents = c.price_cents;
            hint.currency = c.currency.clone();
            hint.list_price_label.clone_from(&label);
            hint.price_label = label;
            purchase_hints.push(hint);
        }
    } else if label.is_some() || (c.price_cents.is_some() && c.currency.is_some()) {
        // A listing priced in minor units with no store text still carries
        // its price; only a listing with neither gets no hint here.
        let mut hint = if seed_source_is_trusted(&c.source) {
            seed_purchase_hint(&c.source, &c.product_id, Some(c.title.clone()), region)
        } else {
            None
        }
        .unwrap_or_else(|| {
            PurchaseHint::link(
                c.source.as_str(),
                c.product_id.as_str(),
                Some(c.title.clone()),
                None,
            )
        });
        hint.price_cents = c.price_cents;
        hint.list_price_cents = c.price_cents;
        hint.currency = c.currency.clone();
        hint.list_price_label.clone_from(&label);
        hint.price_label = label;
        purchase_hints.push(hint);
    }
    let mut rec = Recommendation {
        work_id: c.work_id,
        expression_id: c.expression_id,
        title: c.title,
        authors: c.authors,
        narrators: c.narrators,
        series: c.series,
        series_index: c.series_index,
        asin: c.asin,
        isbn: c.isbn,
        purchase_hints,
        candidate_source: Some(c.source),
        candidate_product_id: Some(c.product_id),
        store_editions,
        seed_categories: c.seed_categories,
        cover_url: c.cover_url,
        subtitle: c.subtitle,
        description: c.description,
        publisher: c.publisher,
        length_minutes: c.length_minutes,
        published_at: c.published_at,
        genres: c.categories,
        language: c.language,
        is_explicit: c.is_explicit,
        seed_title: c.seed_title,
        starter_genre: c.starter_genre,
        ..Default::default()
    };
    rec.work_key = recommendation_map_key(&rec);
    rec
}

/// Adds `rec` to the ranked cards, folding it into the card for its work
/// when there is one (see [`card_relation`]).
///
/// A wish owns its work's card and keeps the edition it names; listings of
/// the same recording add their prices to it, and listings of another
/// recording of the work add only their taste signals. Two store cards of
/// one recording merge as before ([`merge_recommendation`]); of one work in
/// different recordings, the higher-scoring card stays as it is.
pub(crate) fn upsert_recommendation(
    map: &mut HashMap<String, Recommendation>,
    rec: Recommendation,
) {
    let mut found: Option<(String, CardRelation)> = None;
    for (key, existing) in map.iter() {
        match card_relation(&rec, existing) {
            CardRelation::Unrelated => {}
            CardRelation::SameRecording => {
                found = Some((key.clone(), CardRelation::SameRecording));
                break;
            }
            CardRelation::SameWork => {
                if found.is_none() {
                    found = Some((key.clone(), CardRelation::SameWork));
                }
            }
        }
    }
    let Some((old_key, relation)) = found else {
        insert_card(map, rec);
        return;
    };
    let Some(existing) = map.remove(&old_key) else {
        return;
    };
    let (mut owner, other) = if takes_card_from(&rec, &existing) {
        (rec, existing)
    } else {
        (existing, rec)
    };
    match relation {
        CardRelation::SameRecording if owner.from_request && !other.from_request => {
            fold_recording_into_wish(&mut owner, other);
        }
        CardRelation::SameRecording => merge_recommendation(&mut owner, other),
        CardRelation::SameWork | CardRelation::Unrelated => fold_other_recording(&mut owner, other),
    }
    // A wish keeps the key its own entry carries, which clients match on.
    if !owner.from_request || owner.work_key.trim().is_empty() {
        owner.work_key = recommendation_map_key(&owner);
    }
    insert_card(map, owner);
}

/// Inserts `rec` under its map key, qualified with its store and product
/// when another card already holds that key: a key without an ISBN or ASIN
/// names only the title and authors, and two cards are never joined on that.
fn insert_card(map: &mut HashMap<String, Recommendation>, rec: Recommendation) {
    let mut key = recommendation_map_key(&rec);
    if map.contains_key(&key) {
        key = format!(
            "{key}|{}:{}",
            rec.candidate_source.as_deref().unwrap_or("wish"),
            rec.candidate_product_id
                .as_deref()
                .or(rec.work_id.as_deref())
                .unwrap_or(rec.title.as_str())
        );
    }
    map.insert(key, rec);
}

/// Builds shelf-ranking taste from owned sources, liked people, and listening weights.
///
/// # Arguments
///
/// * `books` - Books whose authors, narrators and genres name shelves.
/// * `weights` - How much each book counts (see [`TasteWeights`]).
/// * `listening` - Listening rows that add to the liked authors.
pub(crate) fn shelf_taste(
    books: &[TasteTitle],
    weights: &TasteWeights,
    listening: &[ListeningSignal],
) -> crate::shelves::ShelfTaste {
    use crate::shelves::{heading_key, person_key};
    let mut taste = crate::shelves::ShelfTaste::default();
    // Heading key -> the works behind it, with what each adds.
    let mut behind: HashMap<String, HashMap<String, f64>> = HashMap::new();
    // Headings also named by something that is not a library work.
    let mut unbacked: HashSet<String> = HashSet::new();
    let mut back = |key: String, work: Option<&str>, weight: f64| match work {
        Some(work) => {
            *behind
                .entry(key)
                .or_default()
                .entry(work.to_owned())
                .or_insert(0.0) += weight;
        }
        None => {
            unbacked.insert(key);
        }
    };
    for book in books {
        if !book.source.trim().is_empty() {
            taste.owned_sources.insert(book.source.to_ascii_lowercase());
        }
        let mut weight = 0.0;
        if book.is_finished {
            weight += 3.0;
        }
        if let Some(r) = book.rating_overall {
            if r >= 4.0 {
                weight += 2.0;
            } else if r >= 3.0 {
                weight += 1.0;
            }
        }
        weight *= taste_multiplier(weights, book);
        if weight <= 0.0 {
            continue;
        }
        if let Some(authors) = &book.authors {
            for a in split_tokens_display(authors) {
                back(heading_key("author", &a), Some(&book.work_id), weight);
                let key = person_key(&a);
                let entry = taste.authors.entry(key).or_insert((a.clone(), 0.0));
                entry.0 = a;
                entry.1 += weight;
            }
            taste
                .seed_authors_by_title
                .insert(book.title.to_lowercase(), split_tokens_display(authors));
        }
        if let Some(narrators) = &book.narrators {
            for n in named_narrators(narrators) {
                back(heading_key("narrator", &n), Some(&book.work_id), weight);
                let key = person_key(&n);
                let entry = taste.narrators.entry(key).or_insert((n.clone(), 0.0));
                entry.0 = n;
                entry.1 += weight;
            }
        }
        if let Some(cats) = book.categories.as_ref().or(book.subjects.as_ref()) {
            for c in genre_tokens(cats) {
                back(heading_key("genre", &c), Some(&book.work_id), weight);
                let key = c.to_lowercase();
                let entry = taste.categories.entry(key).or_insert((c.clone(), 0.0));
                entry.0 = c;
                entry.1 += weight;
            }
        }
    }
    for row in listening {
        let weight = listening_engagement(row) * listening_multiplier(weights, row);
        if weight <= 0.0 {
            continue;
        }
        if let Some(authors) = &row.authors {
            for a in split_tokens_display(authors) {
                back(heading_key("author", &a), row.work_id.as_deref(), weight);
                let key = person_key(&a);
                let entry = taste.authors.entry(key).or_insert((a.clone(), 0.0));
                entry.0 = a;
                entry.1 += weight;
            }
        }
    }
    taste.heading_works = behind
        .into_iter()
        .filter(|(key, _)| !unbacked.contains(key))
        .map(|(key, works)| {
            let mut works: Vec<(String, f64)> = works.into_iter().collect();
            works.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            works.truncate(crate::shelves::HEADING_WORKS_CAP);
            (key, works.into_iter().map(|(work, _)| work).collect())
        })
        .collect();
    taste
}

/// Aggregates per-series ownership, finish counts, and in-progress listen depth.
fn build_series_affinity(
    books: &[TasteTitle],
    listening: &[ListeningSignal],
    listening_engagement_by_uuid: &HashMap<String, f64>,
) -> HashMap<String, SeriesAffinity> {
    let mut by_series: HashMap<String, SeriesAffinity> = HashMap::new();
    let book_by_uuid: HashMap<&str, &TasteTitle> =
        books.iter().map(|b| (b.work_id.as_str(), b)).collect();

    for book in books {
        let Some(series) = book
            .series
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let key = series.to_lowercase();
        let entry = by_series.entry(key).or_default();
        entry.owned_count += 1;
        entry.dramatised_count += usize::from(book.dramatised.is_some());
        entry.narrated_count += usize::from(book.narrated.is_some());
        if book.is_finished {
            entry.finished_count += 1;
        }
        if let Some(w) = listening_engagement_by_uuid.get(&book.work_id) {
            if *w > 0.0 {
                entry.listening_count += 1;
                entry.listen_engagement_sum += *w;
            }
        }
        if let Some(idx) = parse_series_index(book.series_index.as_deref()) {
            entry.max_owned_index = Some(match entry.max_owned_index {
                Some(m) => m.max(idx),
                None => idx,
            });
        }
    }

    // Continuous in-progress listen depth via progress rows linked to owned books.
    for row in listening {
        if row.is_finished {
            continue;
        }
        let weight = listening_engagement(row);
        if weight <= 0.0 {
            continue;
        }
        let series = row
            .work_id
            .as_deref()
            .and_then(|u| book_by_uuid.get(u))
            .and_then(|b| b.series.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let Some(series) = series else {
            continue;
        };
        let entry = by_series.entry(series.to_lowercase()).or_default();
        entry.active_listening = true;
        entry.active_listen_weight = entry.active_listen_weight.max(weight);
    }

    by_series
}

/// Score an unowned candidate against incomplete-series / listening affinity.
fn apply_series_completion_score(
    candidate_series: &Option<String>,
    candidate_index: Option<&str>,
    affinity: &HashMap<String, SeriesAffinity>,
    score: &mut f64,
    reasons: &mut Vec<String>,
    categories: &mut Vec<String>,
) {
    let Some(series) = candidate_series
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return;
    };
    let Some(aff) = affinity.get(&series.to_lowercase()) else {
        return;
    };
    if aff.owned_count == 0 {
        return;
    }

    // Owning some of the series and seeing an unowned sibling ⇒ complete the series.
    *score += 6.0 + (aff.owned_count.min(5) as f64 - 1.0) * 1.5;
    reasons.push(format!(
        "complete series (“{series}”; own {})",
        aff.owned_count
    ));
    push_shelf_category(categories, "finish_series");

    if let Some(cand_idx) = parse_series_index(candidate_index) {
        if let Some(max_owned) = aff.max_owned_index {
            if cand_idx > max_owned && cand_idx <= max_owned + 1.5 {
                *score += 8.0;
                reasons.push(format!("next book in series (after {max_owned})"));
            } else if cand_idx > max_owned {
                *score += 3.0;
                reasons.push(format!("later book in series (#{cand_idx})"));
            }
        }
    }

    if aff.active_listen_weight > 0.0 || aff.active_listening {
        // Continuous: a deep listen outweighs a brief open (~2–8).
        let depth = aff
            .active_listen_weight
            .max(if aff.active_listening { 0.5 } else { 0.0 });
        *score += 2.0 + depth * 1.5;
        push_shelf_category(categories, "keep_listening");
        reasons.push(format!(
            "series “{series}” actively being listened to (engagement {depth:.2})"
        ));
    }
    if aff.listen_engagement_sum > 0.0 {
        // Continuous across titles — hours/progress stacked, not a boolean.
        *score += 1.0 + aff.listen_engagement_sum.min(8.0) * 0.65;
        if aff.listening_count >= 2 {
            reasons.push(format!(
                "multiple books in “{series}” being listened to ({}; engagement {:.2})",
                aff.listening_count, aff.listen_engagement_sum
            ));
        } else {
            reasons.push(format!(
                "listening activity in “{series}” (engagement {:.2})",
                aff.listen_engagement_sum
            ));
        }
    }
}

/// Continuous engagement from a listening progress row (≈0.0–6.0).
///
/// **Absolute hours heard** are the primary signal — 50% of a 30‑hour title
/// (15 h) outweighs 50% of a 3‑hour title (1.5 h). Percent complete is only a
/// secondary completion bonus, not the main weight.
///
/// # Arguments
///
/// * `row` - SeaORM query row to project into an RPC DTO.
///
/// # Returns
///
/// `f64` result.
#[must_use]
pub fn listening_engagement(row: &ListeningSignal) -> f64 {
    let mut progress = row.progress.unwrap_or(0.0).clamp(0.0, 1.0);
    if row.is_finished {
        progress = progress.max(1.0);
    }
    if progress <= 0.0 {
        if let (Some(cur), Some(dur)) = (row.current_time_seconds, row.duration_seconds) {
            if dur > 0.0 {
                progress = (cur / dur).clamp(0.0, 1.0);
            }
        }
    }

    // Prefer wall-clock position; fall back to progress × duration for stores
    // that only report a fraction.
    let seconds = row
        .current_time_seconds
        .filter(|s| *s > 0.0)
        .or_else(|| {
            row.duration_seconds
                .filter(|d| *d > 0.0)
                .map(|d| progress * d)
        })
        .unwrap_or(0.0)
        .max(0.0);

    if !row.is_finished && progress <= 0.0 && seconds <= 0.0 {
        return 0.0;
    }

    let hours = seconds / 3600.0;
    // Soft saturation so 15 h ≫ 1.5 h without letting a single marathon dominate.
    // 1.5 h ≈ 1.0, 3 h ≈ 1.7, 15 h ≈ 3.6, 30 h ≈ 4.2
    let from_hours = (hours / (hours + 6.0)) * 5.0;

    // Secondary: finishing (or near-finishing) still matters a little — a
    // completed short book is real engagement, just not equal to 15 hours in.
    let from_completion = if row.is_finished { 1.0 } else { progress * 0.5 };

    (from_hours + from_completion).clamp(0.0, 6.0)
}

pub use crate::identity::parse_series_index;

/// Averages the seed works' stored vectors in the space `opts` names;
/// `None` when similarity is off or none is stored there.
async fn seed_embedding_centroid(
    library: &LibraryStore,
    seed_work_ids: &std::collections::BTreeSet<String>,
    opts: &RecommendOptions,
) -> Result<Option<Vec<f32>>> {
    if !opts.embeddings_enabled || seed_work_ids.is_empty() {
        return Ok(None);
    }
    let ids: Vec<String> = seed_work_ids.iter().cloned().collect();
    let stored = library
        .vectors(
            bookclerk_library::VECTOR_KIND_WORK,
            &opts.vectors.space,
            &ids,
        )
        .await?;
    let mut sum: Option<Vec<f32>> = None;
    let mut count = 0u32;
    // In id order, so the same seeds always sum to the same centroid.
    for id in &ids {
        let Some(bytes) = stored.get(id) else {
            continue;
        };
        let vector = bytes_to_vector(bytes);
        match &mut sum {
            Some(acc) if acc.len() == vector.len() => {
                for (total, x) in acc.iter_mut().zip(&vector) {
                    *total += x;
                }
                count += 1;
            }
            Some(_) => {}
            None => {
                sum = Some(vector);
                count = 1;
            }
        }
    }
    Ok(sum.map(|mut centroid| {
        // A count of seed works, far below f32's exact integers.
        #[allow(clippy::cast_precision_loss)]
        let count = count as f32;
        for x in &mut centroid {
            *x /= count;
        }
        centroid
    }))
}

/// Most points a candidate's genres add. As with [`AUTHOR_POINTS_MAX`], a
/// genre helps a candidate without deciding the row: a close fit to the
/// taste adds up to 6.
const GENRE_POINTS_MAX: f64 = 3.0;

/// Share of the genre points a candidate gets from its seed's genres, when
/// its store gave none of its own: the store found the candidate from the
/// seed, but nothing says it shares the genre.
const SEED_GENRE_SHARE: f64 = 1.0 / 3.0;

/// How a candidate's genres move its score.
#[derive(Debug, Default, PartialEq)]
struct GenreMatch {
    /// Points added to the score.
    score: f64,
    /// One `matches liked category (…)` reason per liked genre matched.
    reasons: Vec<String>,
}

/// Scores a candidate's genres against the genres the person likes.
///
/// Each of the candidate's genres is worth up to [`GENRE_POINTS_MAX`],
/// saturating with how much the person likes it
/// ([`liked_person_points`]), and the candidate gets their **mean**: a
/// genre the person does not read counts as nothing. A broad label nearly
/// every book carries ("Literature & Fiction") so adds little to a book
/// whose other genres are strange to the taste, and a long list of labels
/// adds no more than a short one. A genre counts once, however often the
/// genre ladders repeat it.
///
/// The candidate's own genres count when its store gave any. Only when it
/// gave none do the seed's genres count, at [`SEED_GENRE_SHARE`]: a
/// candidate the store found from a fantasy seed is not fantasy itself (a
/// title search for *The Great Hunt* found a hunting guide).
///
/// # Arguments
///
/// * `own` - Genres the candidate's store listed for it.
/// * `seed` - Genres of the taste seed the store was asked about.
/// * `liked` - Lowercased genre → how much the person likes it.
/// * `share` - Share of the points the candidate's fit to the taste gives
///   ([`liked_person_share`]); `None`, an unknown fit, gives them in full.
fn genre_match(
    own: Option<&str>,
    seed: Option<&str>,
    liked: &HashMap<String, f64>,
    share: Option<f64>,
) -> GenreMatch {
    let own = own.map(genre_tokens).unwrap_or_default();
    let (genres, weight) = if own.is_empty() {
        (seed.map(genre_tokens).unwrap_or_default(), SEED_GENRE_SHARE)
    } else {
        (own, 1.0)
    };
    let mut seen = HashSet::new();
    let mut points = 0.0;
    let mut listed = 0.0;
    let mut reasons = Vec::new();
    for genre in genres {
        let key = genre.to_lowercase();
        let liking = liked.get(&key).copied();
        if !seen.insert(key) {
            continue;
        }
        listed += 1.0;
        if let Some(liking) = liking {
            points += liked_person_points(liking, GENRE_POINTS_MAX);
            reasons.push(format!("matches liked category ({genre})"));
        }
    }
    if reasons.is_empty() {
        return GenreMatch::default();
    }
    GenreMatch {
        score: points / listed * weight * share.unwrap_or(1.0),
        reasons,
    }
}

/// Whether nothing but a browsed genre speaks for candidate `c`: it came
/// from asking a store for a genre's popular titles, not from one of the
/// subject's books, wishes or follows, no liked author, narrator or series
/// is on it, and its measured fit to the taste is none. A title only the
/// pool brought for the genre ([`only_pool_listed`]) is there to fill the
/// shelf with what fits, so it counts as off taste until it is measured,
/// also when a liked person is on it.
///
/// # Arguments
///
/// * `c` - The candidate.
/// * `categories` - The shelf kinds its score has earned so far.
/// * `share` - [`liked_person_share`] of its fit; `None` when it could not
///   be measured, which is not a poor fit.
fn off_taste(
    c: &crate::candidates::StorefrontCandidate,
    categories: &[String],
    share: Option<f64>,
) -> bool {
    if c.starter_genre.is_none() || c.seed_title.is_some() {
        return false;
    }
    match share {
        None => only_pool_listed(&c.origin),
        Some(share) => share <= 0.0 && categories.iter().all(|kind| kind == "genre"),
    }
}

/// What names a candidate's work here: its work, or its store and product
/// when the library placed it in none.
fn listed_work(c: &crate::candidates::StorefrontCandidate) -> (&str, &str) {
    match c.work_id.as_deref() {
        Some(work) => ("", work),
        None => (&c.source, &c.product_id),
    }
}

/// The works among `candidates` that are for children alone: a listing says
/// so, and no listing of the same work names an adult department. One store
/// may leave out what another says, and their cards become one.
fn works_for_children(
    candidates: &[crate::candidates::StorefrontCandidate],
) -> HashSet<(String, String)> {
    use bookclerk_library::Readership;
    let mut children = HashSet::new();
    let mut adults = HashSet::new();
    for c in candidates {
        let work = listed_work(c);
        for text in c.listed_genres() {
            match bookclerk_library::readership_of(text) {
                Some(Readership::Children) => children.insert(work),
                Some(Readership::Adults) => adults.insert(work),
                None => false,
            };
        }
    }
    children
        .difference(&adults)
        .map(|(source, id)| ((*source).to_string(), (*id).to_string()))
        .collect()
}

/// Least share of a taste's books, by weight, that are for children for the
/// taste to be suggested more of them.
const CHILDRENS_MIN_SHARE: f64 = 0.1;

/// Splits a genre / category line into its labels
/// ([`bookclerk_library::genre_labels`]), so "Mystery, Thriller & Suspense"
/// stays one genre.
fn genre_tokens(s: &str) -> Vec<String> {
    bookclerk_library::genre_labels(s)
        .map(str::to_string)
        .collect()
}

/// The narrators a display list names, without credits that name nobody:
/// `Full Cast` on two productions is two casts, so liking one says nothing
/// of the other.
fn named_narrators(s: &str) -> Vec<String> {
    let mut names = split_tokens_display(s);
    names.retain(|name| !bookclerk_resolve::labels::is_full_cast_credit(name));
    names
}

/// Splits a display list on `,; /|&` and trims empty tokens.
fn split_tokens_display(s: &str) -> Vec<String> {
    s.split([',', ';', '/', '|', '&'])
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A person who likes fantasy, and epic fantasy more.
    fn likes_fantasy() -> HashMap<String, f64> {
        HashMap::from([("fantasy".to_string(), 2.0), ("epic".to_string(), 1.0)])
    }

    #[test]
    fn a_liked_person_adds_points_that_saturate() {
        assert!(liked_person_points(0.0, AUTHOR_POINTS_MAX).abs() < f64::EPSILON);
        assert!(liked_person_points(-1.0, AUTHOR_POINTS_MAX).abs() < f64::EPSILON);
        let one_book = liked_person_points(3.0, AUTHOR_POINTS_MAX);
        let twenty_books = liked_person_points(70.0, AUTHOR_POINTS_MAX);
        assert!((one_book - 3.0 * (1.0 - (-1.0_f64).exp())).abs() < 1e-9);
        assert!(twenty_books > one_book && twenty_books <= AUTHOR_POINTS_MAX);
        // A long run of one author's books adds little over a few.
        assert!(twenty_books - liked_person_points(10.0, AUTHOR_POINTS_MAX) < 0.2);
    }

    #[test]
    fn only_the_strongest_liked_author_of_a_candidate_counts() {
        let profile = TasteProfile {
            liked_authors: HashMap::from([("ann".to_string(), 3.0), ("bob".to_string(), 30.0)]),
            liked_narrators: HashMap::new(),
            liked_categories: HashMap::new(),
            childrens_share: None,
            series_affinity: HashMap::new(),
            dramatisations: HeldDramatisations::default(),
            seed_centroid: None,
            semantic: None,
        };
        let (both, reasons, _) =
            score_work_against_taste(Some("Ann, Bob"), None, None, None, &profile, None, None);
        let (bob, _, _) =
            score_work_against_taste(Some("Bob"), None, None, None, &profile, None, None);
        assert!((both - bob).abs() < 1e-9, "{both} {bob}");
        assert_eq!(reasons.len(), 2, "each liked author is still named");
        assert!(bob <= 1.0 + AUTHOR_POINTS_MAX);
    }

    #[test]
    fn liked_person_points_follow_the_fit_to_the_taste() {
        assert!(liked_person_share(AXIS_MIN_FIT).abs() < f64::EPSILON);
        assert!(liked_person_share(0.0).abs() < f64::EPSILON);
        assert!((liked_person_share(AXIS_FULL_FIT) - 1.0).abs() < f64::EPSILON);
        assert!((liked_person_share(1.4) - 1.0).abs() < f64::EPSILON);
        let half = (AXIS_MIN_FIT + AXIS_FULL_FIT) / 2.0;
        assert!((liked_person_share(half) - 0.5).abs() < 1e-6);

        let profile = TasteProfile {
            liked_authors: HashMap::from([("ann".to_string(), 30.0)]),
            liked_narrators: HashMap::from([("nat".to_string(), 30.0)]),
            liked_categories: HashMap::new(),
            childrens_share: None,
            series_affinity: HashMap::from([(
                "the long saga".to_string(),
                SeriesAffinity {
                    owned_count: 3,
                    finished_count: 3,
                    max_owned_index: Some(3.0),
                    ..SeriesAffinity::default()
                },
            )]),
            dramatisations: HeldDramatisations::default(),
            seed_centroid: None,
            semantic: None,
        };
        let score = |series: Option<&str>, index: Option<&str>, share: Option<f64>| {
            score_work_against_taste(
                Some("Ann"),
                Some("Nat"),
                series,
                index,
                &profile,
                None,
                share,
            )
        };
        // A liked author's book of a kind the taste does not hold: no
        // liked-person points, but the reasons still name the author.
        let (off_kind, reasons, _) = score(None, None, Some(0.0));
        assert!((off_kind - 1.0).abs() < 1e-9, "{off_kind}");
        assert!(reasons.iter().any(|reason| reason.contains("liked author")));
        // Unknown fit gives the points in full.
        let (unknown, _, _) = score(None, None, None);
        let full = 1.0
            + liked_person_points(30.0, AUTHOR_POINTS_MAX)
            + liked_person_points(30.0, NARRATOR_POINTS_MAX);
        assert!((unknown - full).abs() < 1e-9, "{unknown}");
        // The next book of a liked series still ranks at a modest fit,
        // above a fully fitting book by the same author outside it.
        let (next, _, _) = score(Some("The Long Saga"), Some("4"), Some(0.0));
        let (fits, _, _) = score(None, None, Some(1.0));
        assert!(next > fits, "{next} {fits}");
    }

    #[test]
    fn a_candidate_is_scored_on_its_own_genres_not_the_seeds() {
        // Found from a fantasy seed, but the store files it under nature.
        let m = genre_match(
            Some("Children's Audiobooks; Animals & Nature"),
            Some("Science Fiction & Fantasy; Fantasy; Epic"),
            &likes_fantasy(),
            None,
        );
        assert_eq!(m, GenreMatch::default());
    }

    #[test]
    fn a_liked_genre_counts_once_however_often_the_ladders_repeat_it() {
        let m = genre_match(
            Some("Science Fiction & Fantasy; Fantasy; Epic; Fantasy"),
            None,
            &likes_fantasy(),
            None,
        );
        // Three genres, one of them not liked.
        let mean = (liked_person_points(2.0, GENRE_POINTS_MAX)
            + liked_person_points(1.0, GENRE_POINTS_MAX))
            / 3.0;
        assert!((m.score - mean).abs() < 1e-9);
        assert_eq!(
            m.reasons,
            vec![
                "matches liked category (Fantasy)".to_string(),
                "matches liked category (Epic)".to_string(),
            ]
        );
    }

    #[test]
    fn the_seeds_genres_count_less_when_the_store_gave_none() {
        let m = genre_match(None, Some("Fantasy"), &likes_fantasy(), None);
        let own = genre_match(Some("Fantasy"), None, &likes_fantasy(), None);
        assert!((m.score - own.score * SEED_GENRE_SHARE).abs() < 1e-9);
        assert!(m.score > 0.0 && m.score < own.score);
        assert_eq!(m.reasons.len(), 1);
    }

    /// In a large library every broad genre weighs hundreds: the points
    /// stay within their most, and follow the book's fit.
    #[test]
    fn genre_points_are_bounded_and_follow_the_fit() {
        let liked = HashMap::from([
            ("literature & fiction".to_string(), 700.0),
            ("science fiction & fantasy".to_string(), 900.0),
            ("space opera".to_string(), 40.0),
        ]);
        let score = |own: &str, share| genre_match(Some(own), None, &liked, share).score;
        let space = "Science Fiction & Fantasy; Space Opera";
        let romance = "Literature & Fiction; Science Fiction & Fantasy; Romance; Harem; Comedy";
        assert!(score(space, None) <= GENRE_POINTS_MAX);
        assert!(score(space, None) > 2.0 * score(romance, None));
        assert!((score(space, Some(0.5)) - score(space, None) / 2.0).abs() < 1e-9);
        let unfit = genre_match(Some(romance), None, &liked, Some(0.0));
        assert!(unfit.score.abs() < f64::EPSILON);
        assert_eq!(unfit.reasons.len(), 2, "the genres are still named");
    }

    #[test]
    fn only_a_browsed_title_with_nothing_else_for_it_is_off_taste() {
        let browsed = || {
            let mut c = crate::candidates::hit_to_candidate(
                "audible",
                bookclerk_source::CatalogHit {
                    product_id: "B0BROWSED1".into(),
                    title: "Popular".into(),
                    ..Default::default()
                },
            );
            c.starter_genre = Some("Action and Adventure".into());
            c
        };
        let genre = [String::from("genre")];
        assert!(off_taste(&browsed(), &genre, Some(0.0)));
        assert!(off_taste(&browsed(), &[], Some(0.0)));
        assert!(!off_taste(&browsed(), &genre, Some(0.1)), "it fits");
        assert!(!off_taste(&browsed(), &genre, None), "not measured");
        let mut pooled = browsed();
        pooled.origin = "also listed in Fantasy".into();
        assert!(off_taste(&pooled, &genre, None), "a fill must be measured");
        assert!(!off_taste(&pooled, &genre, Some(0.1)), "a fill that fits");
        let liked = [String::from("author")];
        assert!(
            off_taste(&pooled, &liked, None),
            "measured, whoever wrote it"
        );
        assert!(!off_taste(&pooled, &liked, Some(0.0)));
        pooled.origin = "libro popular in Fantasy; also listed in Fantasy".into();
        assert!(!off_taste(&pooled, &genre, None), "the store named it too");
        let author = [String::from("author"), String::from("genre")];
        assert!(!off_taste(&browsed(), &author, Some(0.0)));
        let mut related = browsed();
        related.seed_title = Some("Dune".into());
        assert!(!off_taste(&related, &genre, Some(0.0)));
        related.starter_genre = None;
        assert!(!off_taste(&related, &genre, Some(0.0)));
    }

    #[tokio::test]
    async fn a_taste_knows_its_share_of_childrens_books() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        library
            .upsert_account("audible", "acct", "us", Some("Main"), true, "audible")
            .await
            .unwrap();
        // An adult classic the store also files for children is no
        // children's book.
        let both = "Children's Audiobooks > Fantasy; Science Fiction & Fantasy > Fantasy > Epic";
        let childrens = "Children's Audiobooks > Fantasy";
        for n in 0..11 {
            let mut book = bookclerk_library::NewBook::minimal(
                format!("B0SHARE{n:03}"),
                "acct",
                "us",
                format!("Shared Title {n}"),
            );
            book.authors = Some(format!("Author {n}"));
            book.categories = match n {
                0..8 => Some(both.into()),
                8 | 9 => Some(childrens.into()),
                _ => None,
            };
            library.upsert_book(&book).await.unwrap();
        }
        let books = library.taste_titles().await.unwrap();
        let share = |keep: &dyn Fn(&TasteTitle) -> bool| {
            let books: Vec<TasteTitle> = books.iter().filter(|b| keep(b)).cloned().collect();
            build_taste_scores(&books, &TasteWeights::default(), &[]).childrens_share
        };
        assert_eq!(books.len(), 11);
        assert!((share(&|_| true).unwrap() - 0.2).abs() < 1e-9);
        assert_eq!(share(&|b| b.categories.as_deref() == Some(both)), Some(0.0));
        assert_eq!(share(&|b| b.categories.is_none()), None, "none known");
    }

    #[test]
    fn a_work_is_for_children_when_one_listing_says_so_and_none_says_adults() {
        let listed = |source: &str, work: Option<&str>, genres: Option<&str>| {
            let mut c = crate::candidates::hit_to_candidate(
                source,
                bookclerk_source::CatalogHit {
                    product_id: "p".into(),
                    title: "Listed".into(),
                    ..Default::default()
                },
            );
            c.work_id = work.map(str::to_string);
            c.categories = genres.map(str::to_string);
            c
        };
        let kids = Some("Children's Audiobooks > Fantasy");
        let found = works_for_children(&[
            listed("audible", Some("battle"), kids),
            listed("chirp", Some("battle"), Some("Fantasy")),
            listed("audible", Some("ring"), kids),
            listed("libro", Some("ring"), Some("Fantasy > Epic")),
            listed("audible", None, kids),
            listed("chirp", None, None),
        ]);
        let work = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            found,
            HashSet::from([work("", "battle"), work("audible", "p")])
        );

        // One row two stores' listings merged into still knows both labels,
        // whichever text the row keeps.
        let long = Some("Science Fiction; Fantasy; Action; Adventure; Magic; Quests");
        let ladder = Some("Science Fiction & Fantasy > Fantasy > Epic Fantasy Of All Kinds");
        for (other, childrens) in [(long, true), (ladder, false)] {
            for (first, second) in [(kids, other), (other, kids)] {
                let mut map = HashMap::new();
                for (store, genres) in [("audible", first), ("chirp", second)] {
                    let mut c = listed(store, Some("battle"), genres);
                    c.expression_id = Some("read".into());
                    crate::candidates::insert_candidate(
                        &mut map,
                        c,
                        &HashSet::new(),
                        &HashSet::new(),
                        &HashSet::new(),
                    );
                }
                let merged: Vec<_> = map.into_values().collect();
                assert_eq!(merged.len(), 1);
                assert_eq!(
                    works_for_children(&merged).len(),
                    usize::from(childrens),
                    "{other:?}"
                );
            }
        }
    }

    #[test]
    fn a_work_is_off_taste_only_when_every_card_of_it_is() {
        let card = |source: &str, expression: &str, off_taste: bool| Recommendation {
            off_taste,
            ..sunlit_listing(source, &format!("{source}-1"), expression, 1.0)
        };
        for (expression, relation) in [("x-one", "same recording"), ("x-two", "another")] {
            for (first, second) in [(true, true), (true, false), (false, true)] {
                let mut map = HashMap::new();
                upsert_recommendation(&mut map, card("audible", "x-one", first));
                upsert_recommendation(&mut map, card("libro", expression, second));
                assert_eq!(
                    only_card(map).off_taste,
                    first && second,
                    "{relation} {first} {second}"
                );
            }
        }
    }

    /// A dramatisation of a series held as narrated never takes the card
    /// from the narration of the same book, however it scores: folding the
    /// two would put it on the narration's series shelf.
    #[test]
    fn a_yielding_dramatisation_leaves_the_card_to_the_narration() {
        let narration = || Recommendation {
            categories: vec!["finish_series".into()],
            ..sunlit_listing("audible", "narrated", "x-narrated", 1.0)
        };
        let drama = |yields: bool| Recommendation {
            yields,
            ..sunlit_listing("graphicaudio", "drama", "x-drama", 9.0)
        };
        let card = |cards: [Recommendation; 2]| {
            let mut map = HashMap::new();
            for card in cards {
                upsert_recommendation(&mut map, card);
            }
            only_card(map)
        };
        for cards in [[narration(), drama(true)], [drama(true), narration()]] {
            let card = card(cards);
            assert_eq!(card.candidate_product_id.as_deref(), Some("narrated"));
            assert!(card.categories.iter().any(|c| c == "finish_series"));
            assert!(!card.yields);
        }
        // One that yields to nothing wins by its score, as any recording.
        let card = card([narration(), drama(false)]);
        assert_eq!(card.candidate_product_id.as_deref(), Some("drama"));
    }

    /// A store card for one listing of *The Sunlit Man*, in work
    /// `w-sunlit`, recording `expression`.
    fn sunlit_listing(
        source: &str,
        product_id: &str,
        expression: &str,
        score: f64,
    ) -> Recommendation {
        let mut rec = Recommendation {
            work_id: Some("w-sunlit".into()),
            expression_id: Some(expression.into()),
            title: "The Sunlit Man: A Cosmere Novel (GraphicAudio)".into(),
            authors: Some("Brandon Sanderson".into()),
            narrators: Some("A full cast".into()),
            series: Some("Secret Projects".into()),
            series_index: Some("4".into()),
            score,
            cover_url: Some(format!(
                "https://covers.example/{product_id}-longer-cover.jpg"
            )),
            length_minutes: Some(671),
            candidate_source: Some(source.into()),
            candidate_product_id: Some(product_id.into()),
            purchase_hints: vec![PurchaseHint {
                source: source.into(),
                product_id: product_id.into(),
                price_cents: Some(1499),
                price_label: Some("$14.99".into()),
                ..Default::default()
            }],
            categories: vec!["from_store".into(), "author".into()],
            reasons: vec![format!("{source} author")],
            ..Default::default()
        };
        rec.work_key = recommendation_map_key(&rec);
        rec
    }

    /// The wish for the Audible edition of *The Sunlit Man*.
    fn sunlit_wish() -> Recommendation {
        Recommendation {
            work_id: Some("w-sunlit".into()),
            expression_id: Some("x-demeritt".into()),
            title: "The Sunlit Man".into(),
            authors: Some("Brandon Sanderson".into()),
            narrators: Some("William DeMeritt".into()),
            series: Some("The Cosmere".into()),
            series_index: Some("4".into()),
            asin: Some("B0D1KV49FL".into()),
            isbn: Some("9781938570452".into()),
            cover_url: Some("https://covers.example/wished.jpg".into()),
            length_minutes: Some(671),
            score: 40.0,
            from_request: true,
            work_key: "asin:B0D1KV49FL".into(),
            categories: vec!["requests".into()],
            store_editions: vec![StoreEdition::new("audible", "B0D1KV49FL")],
            ..Default::default()
        }
    }

    /// The only card in `map`.
    fn only_card(map: HashMap<String, Recommendation>) -> Recommendation {
        assert_eq!(map.len(), 1, "{:?}", map.keys());
        map.into_values().next().unwrap_or_default()
    }

    /// A store listing of another recording that was ranked first does not
    /// replace the wished edition: the card keeps the wish's title, cover,
    /// series and narrator, and takes neither the other recording's price
    /// nor its store edition.
    #[test]
    fn a_wish_keeps_its_edition_over_another_recording() {
        let mut map = HashMap::new();
        upsert_recommendation(
            &mut map,
            sunlit_listing("chirp", "ga-1", "x-full-cast", 3.0),
        );
        upsert_recommendation(&mut map, sunlit_wish());
        let card = only_card(map);
        assert_eq!(card.title, "The Sunlit Man");
        assert_eq!(card.series.as_deref(), Some("The Cosmere"));
        assert_eq!(card.narrators.as_deref(), Some("William DeMeritt"));
        assert_eq!(
            card.cover_url.as_deref(),
            Some("https://covers.example/wished.jpg")
        );
        assert_eq!(card.asin.as_deref(), Some("B0D1KV49FL"));
        assert_eq!(card.work_key, "asin:B0D1KV49FL");
        assert!(card.purchase_hints.is_empty(), "{:?}", card.purchase_hints);
        assert_eq!(
            card.store_editions,
            vec![StoreEdition::new("audible", "B0D1KV49FL")]
        );
        assert!(card.from_request);
        // The other listing's taste signals still count for the work.
        assert!(card.categories.iter().any(|c| c == "author"));
        assert!(card.reasons.iter().any(|r| r == "chirp author"));
    }

    /// Two wishes for one work in different recordings are one card: the
    /// higher-scoring wish keeps it, and the other wish's uuid stays on it
    /// so the stored feed knows that wish counts toward the card.
    #[test]
    fn a_wish_card_remembers_the_other_recordings_wish() {
        let mut map = HashMap::new();
        let dramatised = Recommendation {
            request_uuid: Some("wish-d".into()),
            ..sunlit_wish()
        };
        let narrated = Recommendation {
            request_uuid: Some("wish-n".into()),
            expression_id: Some("x-narrated".into()),
            asin: Some("B0NARRATED".into()),
            isbn: None,
            work_key: "asin:B0NARRATED".into(),
            score: 10.0,
            ..sunlit_wish()
        };
        upsert_recommendation(&mut map, narrated);
        upsert_recommendation(&mut map, dramatised);
        let card = only_card(map);
        assert_eq!(card.request_uuid.as_deref(), Some("wish-d"));
        assert_eq!(card.folded_request_uuids, vec![String::from("wish-n")]);
    }

    /// Another store's listing of the wished recording adds its price and
    /// store edition, and fills only what the wish lacks.
    #[test]
    fn a_wish_takes_prices_from_its_own_recording() {
        let mut map = HashMap::new();
        let mut libro = sunlit_listing("libro", "li-1", "x-demeritt", 3.0);
        libro.publisher = Some("Dragonsteel".into());
        upsert_recommendation(&mut map, sunlit_wish());
        upsert_recommendation(&mut map, libro);
        let card = only_card(map);
        assert_eq!(card.title, "The Sunlit Man");
        assert_eq!(card.series.as_deref(), Some("The Cosmere"));
        assert_eq!(
            card.cover_url.as_deref(),
            Some("https://covers.example/wished.jpg")
        );
        assert_eq!(card.publisher.as_deref(), Some("Dragonsteel"));
        assert_eq!(card.purchase_hints.len(), 1);
        assert_eq!(card.purchase_hints[0].source, "libro");
        assert!(card
            .store_editions
            .contains(&StoreEdition::new("libro", "li-1")));
    }

    /// Two store cards for different recordings of one work are one card:
    /// the higher-scoring one, with only its own price.
    #[test]
    fn one_card_per_work_keeps_the_owning_recordings_price() {
        let mut map = HashMap::new();
        upsert_recommendation(
            &mut map,
            sunlit_listing("chirp", "ga-1", "x-full-cast", 2.0),
        );
        upsert_recommendation(
            &mut map,
            sunlit_listing("audible", "B0D1KV49FL", "x-demeritt", 5.0),
        );
        let card = only_card(map);
        assert_eq!(card.candidate_source.as_deref(), Some("audible"));
        assert_eq!(card.purchase_hints.len(), 1);
        assert_eq!(card.purchase_hints[0].source, "audible");
        assert!(!card.store_editions.iter().any(|e| e.source == "chirp"));
        assert!((card.score - 5.0).abs() < f64::EPSILON);
    }

    /// Cards the data model has not placed are never joined on their title
    /// and author.
    #[test]
    fn unplaced_cards_with_one_title_stay_apart() {
        let mut map = HashMap::new();
        for (source, product) in [("chirp", "ga-1"), ("libro", "li-1")] {
            let mut rec = sunlit_listing(source, product, "", 1.0);
            rec.work_id = None;
            rec.expression_id = None;
            upsert_recommendation(&mut map, rec);
        }
        assert_eq!(map.len(), 2, "{:?}", map.keys());
    }

    /// A ranked queue entry names the library work its wishes resolve to, so
    /// a client can match its own wish whatever key that wish was stored
    /// under.
    #[test]
    fn a_ranked_entry_names_its_work() {
        let entry = GlobalQueueEntry {
            edition_id: None,
            expression_id: None,
            work_key: "asin:B002V1OF70".into(),
            own_track_only: false,
            work_id: "work-dune".into(),
            recording: None,
            title: "Dune".into(),
            authors: None,
            asin: None,
            isbn: None,
            cover_url: None,
            description: None,
            subtitle: None,
            narrators: None,
            series: None,
            series_index: None,
            publisher: None,
            length_minutes: None,
            published_at: None,
            genres: None,
            language: None,
            store_editions: Vec::new(),
            purchase_hints: Vec::new(),
            wish_count: 2,
            wishers: Vec::new(),
            sample_uuids: Vec::new(),
            first_requested_at: chrono::Utc::now(),
            last_requested_at: chrono::Utc::now(),
        };
        let ranked = RankedQueueEntry::from_global(entry, 0.0, Vec::new());
        let json = serde_json::to_value(&ranked).unwrap();
        assert_eq!(json["work_id"], "work-dune");
        assert_eq!(json["work_key"], "asin:B002V1OF70");
    }

    /// The price a catalog listed shows on the card as the store's list
    /// price: an Audible card is linked from its id, while another store's
    /// card carries the price and waits for the live lookup for its link.
    #[tokio::test]
    async fn a_listed_price_shows_on_the_card() {
        let (store, books) = rated_library().await;
        let candidate =
            |source: &str, product_id: &str, title: &str| crate::candidates::StorefrontCandidate {
                source: source.into(),
                product_id: product_id.into(),
                title: title.into(),
                authors: Some("Ada Author".into()),
                narrators: None,
                series: None,
                series_index: None,
                asin: None,
                isbn: None,
                cover_url: None,
                seed_categories: None,
                origin: "author search".into(),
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
                price_cents: Some(1499),
                currency: Some("USD".into()),
                price_label: Some("$14.99".into()),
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
            };
        let opts = RecommendOptions {
            include_purchase_hints: false,
            embeddings_enabled: false,
            ..RecommendOptions::default()
        };
        let recs = rank_candidates(
            &store,
            &SourceRegistry::new(),
            &reader_languages(&books, &TasteWeights::new(), &[]),
            TasteToRank {
                scores: build_taste_scores(&books, &TasteWeights::new(), &[]),
                semantic: None,
                wishes: &[],
            },
            vec![
                candidate("audible", "B0AUDIBLE1", "Audible Pick"),
                candidate("chirp", "chirp-42", "Chirp Pick"),
            ],
            &opts,
        )
        .await
        .unwrap()
        .recommendations;
        for (title, source) in [("Audible Pick", "audible"), ("Chirp Pick", "chirp")] {
            let rec = recs
                .iter()
                .find(|r| r.title == title)
                .unwrap_or_else(|| panic!("{title} missing: {recs:?}"));
            let hint = rec
                .purchase_hints
                .iter()
                .find(|h| h.source == source)
                .unwrap_or_else(|| panic!("{title} has no {source} hint"));
            assert_eq!(hint.price_cents, Some(1499));
            assert_eq!(hint.list_price_cents, Some(1499));
            assert_eq!(hint.currency.as_deref(), Some("USD"));
            assert_eq!(hint.price_label.as_deref(), Some("$14.99"));
            assert_eq!(hint.list_price_label.as_deref(), Some("$14.99"));
        }
        let audible = recs.iter().find(|r| r.title == "Audible Pick").unwrap();
        assert!(audible.purchase_hints[0].url.is_some(), "{audible:?}");
    }

    /// Candidates in a language the reader does not listen in leave the
    /// ranking; those in the reader's language, or of unknown language,
    /// stay. With no known language in the taste, English is assumed.
    #[tokio::test]
    async fn candidates_in_other_languages_are_dropped() {
        let (store, mut books) = rated_library().await;
        let candidate = |product_id: &str, language: Option<&str>| {
            crate::candidates::hit_to_candidate(
                "chirp",
                bookclerk_source::CatalogHit {
                    product_id: product_id.into(),
                    title: format!("Title {product_id}"),
                    language: language.map(str::to_owned),
                    ..Default::default()
                },
            )
        };
        let pool = || {
            vec![
                candidate("english", Some("English")),
                candidate("spanish", Some("Spanish")),
                candidate("unknown", None),
                candidate("unparsed", Some("Klingon dialect")),
            ]
        };
        let opts = RecommendOptions {
            include_purchase_hints: false,
            embeddings_enabled: false,
            ..RecommendOptions::default()
        };
        let ranked = |books: Vec<TasteTitle>| {
            let store = &store;
            let opts = &opts;
            async move {
                let mut ids: Vec<String> = rank_candidates(
                    store,
                    &SourceRegistry::new(),
                    &reader_languages(&books, &TasteWeights::new(), &[]),
                    TasteToRank {
                        scores: build_taste_scores(&books, &TasteWeights::new(), &[]),
                        semantic: None,
                        wishes: &[],
                    },
                    pool(),
                    opts,
                )
                .await
                .unwrap()
                .recommendations
                .into_iter()
                .filter_map(|r| r.candidate_product_id)
                .collect();
                ids.sort();
                ids
            }
        };
        assert_eq!(
            ranked(books.clone()).await,
            ["english", "unknown", "unparsed"],
            "no known language in the taste means English"
        );
        books[0].language = Some("es".into());
        assert_eq!(
            ranked(books.clone()).await,
            ["spanish", "unknown", "unparsed"]
        );
        let mut english = books[0].clone();
        english.language = Some("english".into());
        books.push(english);
        assert_eq!(
            ranked(books).await,
            ["english", "spanish", "unknown", "unparsed"]
        );
    }

    /// A dramatisation never finishes a series held as narrated, ranks
    /// under a narration that is otherwise alike and stays off the general
    /// shelves of a taste that passes dramatisations over. A series held
    /// dramatised, and one the person follows, still bring theirs.
    #[tokio::test]
    async fn dramatisations_follow_the_taste_and_the_series_held() {
        use bookclerk_library::HeldAs;

        let (store, books) = rated_library().await;
        let held = |work: usize, series: &str, dramatised: bool| {
            let mut book = books[0].clone();
            book.work_id = format!("held-{work}");
            book.series = Some(series.into());
            book.series_index = Some(work.to_string());
            (book.narrated, book.dramatised) = if dramatised {
                (None, Some(HeldAs::Included))
            } else {
                (Some(HeldAs::Bought), None)
            };
            book.is_finished = false;
            book.rating_overall = None;
            book.narrators = Some("A Full Cast, Nat Narrator".into());
            book
        };
        let candidate = |id: &str, title: &str, series: Option<&str>, origin: &str| {
            let mut hit = bookclerk_source::CatalogHit {
                product_id: id.into(),
                title: title.into(),
                origin: origin.into(),
                ..Default::default()
            };
            hit.series_entries = bookclerk_source::records::series_entries(series, Some("41"));
            crate::candidates::hit_to_candidate("audible", hit)
        };
        let pool = || {
            vec![
                candidate("narrated", "Network Effect", Some("Murderbot"), "series"),
                candidate(
                    "drama",
                    "System Collapse [Dramatized Adaptation]",
                    Some("Murderbot"),
                    "series",
                ),
                candidate(
                    "drama-series",
                    "Winter 4 (Dramatized Adaptation)",
                    Some("Impact"),
                    "series",
                ),
                candidate("plain", "A Stranger", None, "similar"),
                candidate("plain-drama", "A Stranger: An Audio Drama", None, "similar"),
                candidate(
                    "followed-drama",
                    "Another: An Audio Drama",
                    None,
                    crate::precompute::FOLLOW_ORIGIN,
                ),
            ]
        };
        let opts = RecommendOptions {
            include_purchase_hints: false,
            embeddings_enabled: false,
            ..RecommendOptions::default()
        };
        let rank = |books: Vec<TasteTitle>| {
            let (store, opts, pool) = (&store, &opts, pool());
            async move {
                let scores = build_taste_scores(&books, &TasteWeights::new(), &[]);
                assert!(scores.liked_narrators.contains_key("nat narrator"));
                assert!(!scores.liked_narrators.contains_key("a full cast"));
                rank_candidates(
                    store,
                    &SourceRegistry::new(),
                    &reader_languages(&books, &TasteWeights::new(), &[]),
                    TasteToRank {
                        scores,
                        semantic: None,
                        wishes: &[],
                    },
                    pool,
                    opts,
                )
                .await
                .unwrap()
                .recommendations
                .into_iter()
                .filter_map(|r| Some((r.candidate_product_id.clone()?, r)))
                .collect::<HashMap<String, Recommendation>>()
            }
        };
        let finishes = |r: &Recommendation| r.categories.iter().any(|c| c == "finish_series");

        let mut library: Vec<TasteTitle> = (0..40).map(|at| held(at, "Murderbot", false)).collect();
        library.push(held(40, "Impact", true));
        let recs = rank(library).await;
        assert!(finishes(&recs["narrated"]));
        assert!(!finishes(&recs["drama"]), "{:?}", recs["drama"]);
        assert!(recs["drama"].yields && !recs["narrated"].yields);
        assert!(finishes(&recs["drama-series"]));
        assert!(recs["plain-drama"].score < recs["plain"].score);
        for id in ["plain-drama", "drama", "drama-series"] {
            assert!(recs[id].passed_over, "{id}");
        }
        for id in ["narrated", "plain", "followed-drama"] {
            assert!(!recs[id].passed_over, "{id}");
        }

        // A series held in both kinds goes on dramatised only for a taste
        // that takes to dramatisations.
        let both = |narrations: usize| {
            let mut library: Vec<TasteTitle> =
                (0..narrations).map(|at| held(at, "Other", false)).collect();
            library.push(held(41, "Impact", true));
            library.push(held(42, "Impact", true));
            library.push(held(43, "Impact", false));
            library
        };
        assert!(!finishes(&rank(both(40)).await["drama-series"]));
        assert!(finishes(&rank(both(1)).await["drama-series"]));

        // An included title says little until someone rates any part of
        // it; a podcast says nothing.
        let weight = |edit: &dyn Fn(&mut TasteTitle)| {
            let mut drama = held(41, "Impact", true);
            edit(&mut drama);
            let mut library: Vec<TasteTitle> = (0..40).map(|at| held(at, "Other", false)).collect();
            library.push(drama);
            build_taste_scores(&library, &TasteWeights::new(), &[])
                .dramatisations
                .weight()
        };
        let unplayed = weight(&|_| {});
        assert!(weight(&|drama| drama.rating_story = Some(4.0)) > unplayed);
        assert!(weight(&|drama| drama.rating_performance = Some(4.0)) > unplayed);
        assert!(weight(&|drama| drama.is_podcast = true) < unplayed);

        // Too few books to tell: the series rule alone holds.
        let recs = rank(vec![held(1, "Murderbot", false)]).await;
        assert!(!finishes(&recs["drama"]));
        assert!(!recs["plain-drama"].passed_over);
        assert!(recs["drama"].yields && !recs["plain-drama"].yields);
        assert!((recs["plain-drama"].score - recs["plain"].score).abs() < 1e-9);
    }

    /// A chosen language, or every language, stands in for the detected
    /// ones; no choice, or one that names no language, does not.
    #[test]
    fn a_language_preference_names_the_shelf_languages() {
        let of = ShelfLanguages::of_preference;
        assert_eq!(of(None), None);
        assert_eq!(of(Some(" ")), None);
        assert_eq!(of(Some("not a language")), None);
        assert_eq!(of(Some("__all__")), Some(ShelfLanguages::Every));
        let spanish = of(Some("es")).unwrap();
        assert_eq!(of(Some("Spanish")), Some(spanish.clone()));
        assert!(spanish.allows("es") && !spanish.allows("en"));
        assert!(ShelfLanguages::Every.allows("en"));
    }

    /// A ranking without a stored taste follows the preferred language it is
    /// given, and detects the languages without one.
    #[test]
    fn a_direct_ranking_follows_the_preferred_language() {
        let languages = |choice: Option<&str>| {
            let opts = RecommendOptions {
                discover_language: choice.map(String::from),
                ..RecommendOptions::default()
            };
            chosen_or_reader_languages(&opts, &[], &[])
        };
        assert!(languages(Some("es")).allows("es") && !languages(Some("es")).allows("en"));
        assert!(languages(Some(EVERY_LANGUAGE)).allows("es"));
        assert!(languages(None).allows("en") && !languages(None).allows("es"));
    }

    /// One edition in another language among many books does not open the
    /// shelves to that language; finishing or liking a book in it, or
    /// owning a real share of books in it, does.
    #[tokio::test]
    async fn one_unstarted_edition_adds_no_reader_language() {
        let (_store, books) = rated_library().await;
        let title = |n: usize, language: &str| {
            let mut book = books[0].clone();
            book.work_id = format!("work-{n}");
            book.language = Some(language.into());
            book.is_finished = false;
            book.rating_overall = None;
            book
        };
        let codes = |books: &[TasteTitle], weights: &TasteWeights, rows: &[ListeningSignal]| {
            match reader_languages(books, weights, rows) {
                ShelfLanguages::Only(codes) => codes.into_iter().collect::<Vec<String>>(),
                ShelfLanguages::Every => panic!("books never name every language"),
            }
        };
        let none = TasteWeights::new();
        let mut library: Vec<TasteTitle> = (0..40).map(|n| title(n, "english")).collect();
        library.push(title(40, "spanish"));
        assert_eq!(codes(&library, &none, &[]), ["en"]);

        // A started book is not enough; a finished one is.
        let row = |is_finished: bool| ListeningSignal {
            identity_id: None,
            provider: "abs".into(),
            external_user_id: "u1".into(),
            work_id: Some("work-40".into()),
            authors: None,
            progress: Some(0.1),
            current_time_seconds: None,
            duration_seconds: None,
            is_finished,
            last_listened_at: None,
        };
        assert_eq!(codes(&library, &none, &[row(false)]), ["en"]);
        assert_eq!(codes(&library, &none, &[row(true)]), ["en", "es"]);

        let mut finished = library.clone();
        finished[40].is_finished = true;
        assert_eq!(codes(&finished, &none, &[]), ["en", "es"]);
        // Another member finished it: it is not this reader's evidence.
        let blended = TasteWeights::from([("work-40".to_string(), 0.5)]);
        assert_eq!(codes(&finished, &blended, &[]), ["en"]);

        let mut rated = library.clone();
        rated[40].rating_overall = Some(2.0);
        assert_eq!(codes(&rated, &none, &[]), ["en"]);
        rated[40].rating_overall = Some(3.0);
        assert_eq!(codes(&rated, &none, &[]), ["en", "es"]);

        // Four of 44 books fall short of a tenth, five of 45 do not.
        library.extend((41..44).map(|n| title(n, "spanish")));
        assert_eq!(codes(&library, &none, &[]), ["en"]);
        library.push(title(44, "spanish"));
        assert_eq!(codes(&library, &none, &[]), ["en", "es"]);

        // A person's only book counts beside a large household's.
        let household: TasteWeights = (0..40).map(|n| (format!("work-{n}"), 0.5)).collect();
        assert_eq!(codes(&library[..41], &household, &[]), ["en", "es"]);

        // Exactly a tenth of the books counts at fractional weights too.
        let shared = |spanish: usize| -> Vec<TasteTitle> {
            (0..100)
                .map(|n| title(n, if n < spanish { "spanish" } else { "english" }))
                .collect()
        };
        let lent: TasteWeights = (0..100).map(|n| (format!("work-{n}"), 0.08)).collect();
        assert_eq!(codes(&shared(10), &lent, &[]), ["en", "es"]);
        assert_eq!(codes(&shared(9), &lent, &[]), ["en"]);

        // With no language at a tenth, the most common ones still count.
        let many: Vec<TasteTitle> = [
            "en", "es", "fr", "de", "it", "pt", "ja", "zh", "ko", "nl", "sv", "da",
        ]
        .iter()
        .enumerate()
        .map(|(n, code)| title(n, code))
        .collect();
        assert_eq!(codes(&many, &none, &[]).len(), 12);
    }

    /// A store holding one unfinished book rated 5 by "Ada Author", and the
    /// household's titles.
    async fn rated_library() -> (LibraryStore, Vec<TasteTitle>) {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        store
            .upsert_account("audible", "acct", "us", Some("Main"), true, "audible")
            .await
            .unwrap();
        let mut book = bookclerk_library::NewBook::minimal("B000001", "acct", "us", "Liked");
        book.authors = Some("Ada Author".into());
        let book = store.upsert_book(&book).await.unwrap();
        let ada = store
            .create_user(bookclerk_library::UserRole::Owner, Some("Ada"), None)
            .await
            .unwrap();
        let work = store
            .work_of_holding(&book.holding_id)
            .await
            .unwrap()
            .unwrap();
        store
            .set_user_title_state(
                ada.id,
                &work,
                &bookclerk_library::UserBookFields {
                    rating_overall: Some(5.0),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        let books = household_taste(&store).await.unwrap();
        (store, books)
    }

    /// Another store's edition of an owned book is dropped from the
    /// candidates by its work, though it shares no id with the library; a
    /// sequel and an unknown title stay, and so does everything for a
    /// library with no books.
    #[tokio::test]
    async fn another_edition_of_an_owned_book_is_not_a_candidate() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let candidate = |source: &str, product: &str, title: &str| {
            let mut c = crate::candidates::hit_to_candidate(
                source,
                bookclerk_source::CatalogHit {
                    product_id: product.into(),
                    title: title.into(),
                    work_kind: bookclerk_source::records::WorkKind::Book,
                    expression_kind: bookclerk_source::records::ExpressionKind::Narration,
                    media_kind: bookclerk_source::records::MediaKind::Audio,
                    ..bookclerk_source::CatalogHit::default()
                },
            );
            c.authors = Some("Frank Herbert".into());
            c
        };
        let mut chirp_dune = candidate("chirp", "chirp-dune", "Dune");
        chirp_dune.isbn = Some("9781427201447".into());
        let mut audible_dune = candidate("audible", "B0OTHER001", "Dune");
        audible_dune.asin = Some("B0OTHER001".into());
        let pool = || {
            vec![
                chirp_dune.clone(),
                candidate("libro", "messiah", "Dune Messiah"),
                audible_dune.clone(),
                candidate("libro", "unknown", "The Dosadi Experiment"),
            ]
        };
        let titles = |kept: &[crate::candidates::StorefrontCandidate]| {
            kept.iter()
                .map(|c| c.product_id.clone())
                .collect::<Vec<_>>()
        };

        let empty = retain_unowned_works(&store, pool()).await.unwrap();
        assert_eq!(
            titles(&empty).len(),
            4,
            "a new library keeps every candidate"
        );

        store
            .upsert_account("audible", "acct", "us", Some("Main"), true, "audible")
            .await
            .unwrap();
        let mut dune = bookclerk_library::NewBook::minimal("B002V1OF70", "acct", "us", "Dune");
        dune.authors = Some("Frank Herbert".into());
        dune.asin = Some("B002V1OF70".into());
        dune.series = Some("Dune".into());
        dune.series_index = Some("1".into());
        store.upsert_book(&dune).await.unwrap();

        let kept = retain_unowned_works(&store, pool()).await.unwrap();
        assert_eq!(titles(&kept), ["messiah", "unknown"]);

        // A pooled candidate's own work decides, whatever its text says.
        let held_work = store
            .work_for(&bookclerk_library::TitleQuery {
                title: "Dune",
                authors: Some("Frank Herbert"),
                asin: Some("B002V1OF70"),
                isbn: None,
                series: None,
                series_index: None,
            })
            .await
            .unwrap()
            .unwrap();
        let mut renamed = candidate("libro", "renamed", "A Desert Planet Saga");
        renamed.work_id = Some(held_work);
        let mut other = candidate("libro", "other-work", "Dune");
        other.work_id = Some(String::from("work-not-held"));
        let kept = retain_unowned_works(&store, vec![renamed, other])
            .await
            .unwrap();
        assert_eq!(titles(&kept), ["other-work"]);

        // A dramatisation of a held book is one of its editions, also when
        // the pool placed it in a work of its own; one of another book is
        // not.
        let live = candidate("audible", "live", "Dune [Dramatized Adaptation]");
        let mut pooled = candidate("audible", "pooled", "Dune (1 of 2) [Dramatized Adaptation]");
        pooled.work_id = Some(String::from("work-of-its-own"));
        let sequel = candidate("audible", "sequel", "Dune Messiah [Dramatized Adaptation]");
        let kept = retain_unowned_works(&store, vec![live, pooled, sequel])
            .await
            .unwrap();
        assert_eq!(titles(&kept), ["sequel"]);

        // No candidates, or one with no title to place, pass through.
        assert!(retain_unowned_works(&store, Vec::new())
            .await
            .unwrap()
            .is_empty());
        let untitled = candidate("chirp", "untitled", "  ");
        let kept = retain_unowned_works(&store, vec![untitled]).await.unwrap();
        assert_eq!(titles(&kept), ["untitled"]);
    }

    /// Owning the first book of a series does not count as owning its
    /// sequel, so a wish for the sequel reaches the queue and the shelves.
    #[tokio::test]
    async fn owning_a_series_namesake_does_not_own_its_sequel() {
        let store = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        store
            .upsert_account("audible", "acct", "us", Some("Main"), true, "audible")
            .await
            .unwrap();
        let mut dune = bookclerk_library::NewBook::minimal("B002V1OF70", "acct", "us", "Dune");
        dune.authors = Some("Frank Herbert".into());
        dune.asin = Some("B002V1OF70".into());
        dune.series = Some("Dune".into());
        dune.series_index = Some("1".into());
        store.upsert_book(&dune).await.unwrap();
        // Each wish names the work it resolves to: Dune's own, or a catalog
        // work for a book the library does not hold.
        let work = |title: &'static str, isbn: Option<&'static str>| {
            let store = &store;
            async move {
                store
                    .work_for_wish(&bookclerk_library::TitleQuery {
                        title,
                        authors: Some("Frank Herbert"),
                        asin: None,
                        isbn,
                        series: None,
                        series_index: None,
                    })
                    .await
                    .unwrap()
                    .0
            }
        };
        let entry = |title: &str, work_id: String| GlobalQueueEntry {
            edition_id: None,
            expression_id: None,
            work_key: String::new(),
            own_track_only: false,
            work_id,
            recording: None,
            title: title.into(),
            authors: Some("Frank Herbert".into()),
            asin: None,
            isbn: None,
            cover_url: None,
            description: None,
            subtitle: None,
            narrators: None,
            series: None,
            series_index: None,
            publisher: None,
            length_minutes: None,
            published_at: None,
            genres: None,
            language: None,
            store_editions: Vec::new(),
            purchase_hints: Vec::new(),
            wish_count: 1,
            wishers: Vec::new(),
            sample_uuids: Vec::new(),
            first_requested_at: chrono::Utc::now(),
            last_requested_at: chrono::Utc::now(),
        };
        let dune = entry("Dune", work("Dune", None).await);
        let messiah = entry(
            "Dune Messiah",
            work("Dune Messiah", Some("9781427202376")).await,
        );
        let children = entry("Children of Dune", work("Children of Dune", None).await);
        // The whole queue is asked about at once; only the held work
        // comes back.
        let queue = [dune.clone(), messiah, children];
        let held = satisfied_queue_entries(&store, &queue).await.unwrap();
        assert_eq!(held, std::collections::BTreeSet::from([dune.entry_key()]));
    }

    #[tokio::test]
    async fn a_highly_rated_book_makes_its_author_liked() {
        let (store, books) = rated_library().await;
        let profile = build_taste_profile(
            &store,
            &books,
            &TasteWeights::new(),
            &[],
            &RecommendOptions::default(),
        )
        .await
        .unwrap();
        let weight = profile.liked_authors.get("ada author").copied();
        assert!(
            weight.is_some_and(|w| w >= 2.0),
            "a 5-star rating adds at least 2 to its author: {weight:?}"
        );
    }

    #[tokio::test]
    async fn shelf_taste_weights_a_highly_rated_book() {
        let (_store, books) = rated_library().await;
        let taste = shelf_taste(&books, &TasteWeights::new(), &[]);
        assert_eq!(
            taste.authors.get("ada author"),
            Some(&("Ada Author".to_owned(), 2.0))
        );
        assert!(!taste.owned_sources.is_empty());
    }

    #[test]
    fn a_blended_listen_counts_at_its_book_weight() {
        let row = |work_id: &str| crate::listening::ListeningSignal {
            identity_id: None,
            provider: String::from("abs"),
            external_user_id: String::from("u1"),
            work_id: Some(work_id.to_owned()),
            authors: Some(String::from("Ann Author")),
            progress: Some(0.5),
            current_time_seconds: Some(3_600.0),
            duration_seconds: Some(7_200.0),
            is_finished: false,
            last_listened_at: None,
        };
        let full = listening_engagement(&row("mine"));
        let mut weights = TasteWeights::new();
        weights.insert(String::from("household"), 0.5);
        let taste = shelf_taste(&[], &weights, &[row("mine"), row("household")]);
        let weight = taste.authors.get("ann author").map(|(_, w)| *w);
        assert_eq!(weight, Some(full * 1.5));
        // The heading is named from both works, the heavier first.
        assert_eq!(
            taste.heading_works.get("author:ann author"),
            Some(&vec![String::from("mine"), String::from("household")])
        );
        // A listen with no work names the author too: no work alone can
        // take the heading away.
        let mut loose = row("mine");
        loose.work_id = None;
        let taste = shelf_taste(&[], &weights, &[row("mine"), loose]);
        assert!(taste.heading_works.is_empty(), "{:?}", taste.heading_works);
    }

    #[test]
    fn one_listen_reported_twice_counts_once() {
        let row = |provider: &str, seconds: f64, finished: bool| ListeningSignal {
            identity_id: None,
            provider: provider.to_owned(),
            external_user_id: String::from("u1"),
            work_id: Some(String::from("w1")),
            authors: Some(String::from("Ann Author")),
            progress: None,
            current_time_seconds: Some(seconds),
            duration_seconds: Some(36_000.0),
            is_finished: finished,
            last_listened_at: None,
        };
        let weights = TasteWeights::new();
        // The same listen from two integrations, one a little behind,
        // and a row of another work's.
        let ahead = row("abs", 18_000.0, false);
        let behind = row("audible", 17_000.0, false);
        let mut other = row("abs", 3_600.0, false);
        other.work_id = Some(String::from("w2"));
        let once = listening_engagement(&ahead);
        let rows = [behind.clone(), ahead.clone(), other.clone()];
        let seeds = seed_weights(&[], &weights, &rows);
        assert_eq!(seeds.get("w1"), Some(&once));
        assert_eq!(seeds.get("w2"), Some(&listening_engagement(&other)));
        let scores = build_taste_scores(&[], &weights, &rows);
        assert_eq!(
            scores.liked_authors.get("ann author"),
            Some(&(once + listening_engagement(&other)))
        );
        // Finished on both: a finish is one finish, and a listen through
        // it again leaves the same row.
        let done = [row("abs", 36_000.0, true), row("audible", 36_000.0, true)];
        assert_eq!(
            seed_weights(&[], &weights, &done).get("w1"),
            Some(&listening_engagement(&done[0]))
        );
        // Rows with no work are each their own.
        let mut loose = ahead.clone();
        loose.work_id = None;
        assert_eq!(
            strongest_listens(&[loose.clone(), loose], &weights).len(),
            2
        );
    }

    #[tokio::test]
    async fn a_wished_axis_member_is_measured_as_the_radar_measures_it() {
        use crate::taste_profile::{
            vector_stamp, AxisDraft, Evidence, ProfileMember, SeedCoverage,
        };
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let space = bookclerk_library::VectorSpace {
            model: "@embedder/axes".into(),
            revision: "r1".into(),
            packs: String::new(),
        };
        // Two axes; the wished work is on the first.
        let works: Vec<(&str, [f32; 4])> = vec![
            ("wished", [1.0, 0.3, 0.0, 0.0]),
            ("x2", [1.0, -0.1, 0.1, 0.0]),
            ("x3", [0.9, 0.0, -0.1, 0.0]),
            ("y1", [0.0, 1.0, 0.0, 0.1]),
            ("y2", [0.1, 1.0, 0.0, -0.1]),
        ];
        let member = |id: &str, vector: &[f32]| ProfileMember {
            work_id: id.into(),
            weight: 1.0,
            evidence: vec![Evidence::Wished],
            also: Vec::new(),
            built_with: Some(vector_stamp(vector)),
        };
        let group = |name: &str, prefix: &str| AxisDraft {
            name: name.into(),
            named_after: None,
            members: works
                .iter()
                .filter(|(id, _)| id.starts_with(prefix) || (prefix == "x" && *id == "wished"))
                .map(|(id, vector)| (member(id, vector), vector.as_slice()))
                .collect(),
        };
        let semantic = SemanticProfile::assemble(
            &space,
            vec![group("X", "x"), group("Y", "y")],
            Vec::new(),
            None,
            SeedCoverage {
                wanted: works.len(),
                with_vector: works.len(),
            },
        );
        assert_eq!(semantic.axes.len(), 2);
        // The wished work's own vector, and a store text that reads the
        // same; a second wished text whose work has no vector stored.
        let own = crate::embed::vector_to_bytes(&works[0].1);
        library
            .put_vectors(
                bookclerk_library::VECTOR_KIND_WORK,
                &space,
                4,
                &[bookclerk_library::NewVector {
                    target_id: "wished",
                    vector: &own,
                    text_hash: "work text",
                }],
            )
            .await
            .unwrap();
        let text = String::from("the wished title");
        let hash = text_hash(&text);
        library
            .put_vectors(
                bookclerk_library::VECTOR_KIND_TEXT,
                &space,
                4,
                &[bookclerk_library::NewVector {
                    target_id: &hash,
                    vector: &own,
                    text_hash: &hash,
                }],
            )
            .await
            .unwrap();
        let profile = TasteProfile {
            liked_authors: HashMap::new(),
            liked_narrators: HashMap::new(),
            liked_categories: HashMap::new(),
            childrens_share: None,
            series_affinity: HashMap::new(),
            dramatisations: HeldDramatisations::default(),
            seed_centroid: None,
            semantic: Some(semantic.clone()),
        };
        let opts = RecommendOptions {
            vectors: VectorSource::new(space.clone(), None),
            ..RecommendOptions::default()
        };
        let similarity = TasteSimilarity::load(
            &library,
            &profile,
            &opts,
            std::slice::from_ref(&text),
            &["wished".into(), "x2".into(), "elsewhere".into()],
        )
        .await
        .unwrap();
        // The radar's fit of the work: by its own vector, without itself.
        let radar = semantic
            .fit_known_stamped(&space, &works[0].1, "wished", &vector_stamp(&works[0].1))
            .unwrap();
        let expected = axis_fit(&semantic, &radar).unwrap();
        assert_eq!(expected.2.map(|interest| interest.axis), radar.best_axis());
        assert_eq!(
            similarity.fit_of(&text, Some("wished")),
            Some(Some(expected))
        );
        // Measured by its text alone, the axis that holds it lifts it.
        let (by_text, ..) = similarity.fit_of(&text, None).unwrap().unwrap();
        assert!(
            by_text > radar.aggregate,
            "{by_text} vs {}",
            radar.aggregate
        );
        // A member with no stored vector, and a work on no axis, answer by
        // their text.
        assert_eq!(
            similarity.fit_of(&text, Some("x2")),
            similarity.fit_of(&text, None)
        );
        assert_eq!(
            similarity.fit_of(&text, Some("elsewhere")),
            similarity.fit_of(&text, None)
        );
        assert_eq!(
            similarity.person_share_of(&text, Some("wished")),
            Some(liked_person_share(radar.aggregate))
        );
        // Measured against the wishes: the text reads as the wished work
        // does, and a wish with no vector stored (or named twice) adds
        // nothing.
        assert!(similarity.wish_fits_of(&text).is_empty());
        let similarity = similarity
            .with_wishes(
                &library,
                &space,
                &["wished".into(), "missing".into(), "wished".into()],
            )
            .await
            .unwrap();
        let fits = similarity.wish_fits_of(&text);
        assert_eq!(fits.len(), 1, "{fits:?}");
        assert_eq!(fits[0].0, "wished");
        assert!((fits[0].1 - 1.0).abs() < 1e-5, "{fits:?}");
        assert!(similarity.wish_fits_of("a text never embedded").is_empty());
        // The stand-in keeps no vectors to measure wishes by.
        let none = TasteSimilarity::none()
            .with_wishes(&library, &space, &["wished".into()])
            .await
            .unwrap();
        assert!(none.wish_fits_of(&text).is_empty());
    }

    #[tokio::test]
    async fn a_taste_with_axes_ranks_a_book_by_its_best_axis() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let space = bookclerk_library::VectorSpace {
            model: "@embedder/axes".into(),
            revision: "r1".into(),
            packs: String::new(),
        };
        // Texts along one axis, between two, and along none of the three.
        let texts: Vec<(String, [f32; 4])> = vec![
            ("on x".into(), [1.0, 0.0, 0.0, 0.0]),
            ("between x and y".into(), [1.0, 1.0, 0.0, 0.0]),
            ("on y, mostly".into(), [0.1, 1.0, 0.0, 0.0]),
            ("elsewhere".into(), [0.0, 0.0, 0.0, 1.0]),
        ];
        let rows: Vec<(String, Vec<u8>)> = texts
            .iter()
            .map(|(text, vector)| (text_hash(text), crate::embed::vector_to_bytes(vector)))
            .collect();
        let new: Vec<bookclerk_library::NewVector<'_>> = rows
            .iter()
            .map(|(hash, bytes)| bookclerk_library::NewVector {
                target_id: hash,
                vector: bytes,
                text_hash: hash,
            })
            .collect();
        library
            .put_vectors(bookclerk_library::VECTOR_KIND_TEXT, &space, 4, &new)
            .await
            .unwrap();
        let profile = TasteProfile {
            liked_authors: HashMap::new(),
            liked_narrators: HashMap::new(),
            liked_categories: HashMap::new(),
            childrens_share: None,
            series_affinity: HashMap::new(),
            dramatisations: HeldDramatisations::default(),
            // A centroid between the axes, close to none of them: what the
            // axes replace.
            seed_centroid: Some(vec![1.0, 1.0, 1.0, 0.0]),
            semantic: Some(SemanticProfile::measured(
                &space,
                &[
                    (&[1.0, 0.0, 0.0, 0.0], 1.0, 0.0, 1.0),
                    (&[0.0, 1.0, 0.0, 0.0], 1.0, 0.0, 1.0),
                    (&[0.0, 0.0, 1.0, 0.0], 1.0, 0.0, 1.0),
                ],
            )),
        };
        let opts = RecommendOptions {
            vectors: VectorSource::new(space.clone(), None),
            ..RecommendOptions::default()
        };
        let all: Vec<String> = texts.iter().map(|(text, _)| text.clone()).collect();
        let similarity = TasteSimilarity::load(&library, &profile, &opts, &all, &[])
            .await
            .unwrap();
        let score = |text: &str| similarity.boost(text).map(|boost| boost.score);
        // An axis carries its own scale.
        let on_x = score("on x").unwrap();
        assert!((on_x - AXIS_FIT_WEIGHT).abs() < 1e-6, "{on_x}");
        // 0.707 on both: a book scores as its best axis, so near two
        // interests is no better than at the middle of one.
        let between = score("between x and y").unwrap();
        assert!((between - std::f64::consts::FRAC_1_SQRT_2 * AXIS_FIT_WEIGHT).abs() < 1e-3);
        assert!(
            between < on_x,
            "the best axis decides, not how many are near"
        );
        assert!(score("on y, mostly").unwrap() <= on_x);
        assert_eq!(score("elsewhere"), None);
        assert_eq!(score("never embedded"), None);
        let nearest = similarity.boost("on y, mostly").unwrap().similarity;
        assert!(nearest > 0.99, "the cosine to the best axis: {nearest}");

        // A text's score does not move with the texts ranked beside it: a
        // dozen more texts close to x, and the same texts in another
        // order or one alone, leave every score as it was.
        let crowd_texts: Vec<String> = (0..12).map(|at| format!("crowd {at}")).collect();
        let bytes = crate::embed::vector_to_bytes(&[0.6, 0.0, 0.0, 0.8]);
        let hashes: Vec<String> = crowd_texts.iter().map(|text| text_hash(text)).collect();
        let more: Vec<bookclerk_library::NewVector<'_>> = hashes
            .iter()
            .map(|hash| bookclerk_library::NewVector {
                target_id: hash,
                vector: &bytes,
                text_hash: hash,
            })
            .collect();
        library
            .put_vectors(bookclerk_library::VECTOR_KIND_TEXT, &space, 4, &more)
            .await
            .unwrap();
        let mut crowd: Vec<String> = all.iter().chain(&crowd_texts).cloned().collect();
        crowd.reverse();
        let among = TasteSimilarity::load(&library, &profile, &opts, &crowd, &[])
            .await
            .unwrap();
        let alone = TasteSimilarity::load(&library, &profile, &opts, &all[1..2], &[])
            .await
            .unwrap();
        for (text, _) in &texts {
            assert_eq!(among.boost(text), similarity.boost(text), "{text}");
        }
        assert_eq!(
            alone.boost("between x and y"),
            similarity.boost("between x and y")
        );
        let crowded = among.boost("crowd 0").unwrap();
        assert!((crowded.score - 0.6 * AXIS_FIT_WEIGHT).abs() < 1e-5);

        // A profile of another space is not measured against at all.
        let other = bookclerk_library::VectorSpace {
            revision: "r2".into(),
            ..space.clone()
        };
        let kept = TasteProfile::from_scores(
            &library,
            TasteScores::default(),
            profile.semantic.clone(),
            &RecommendOptions {
                vectors: VectorSource::new(other, None),
                ..RecommendOptions::default()
            },
        )
        .await
        .unwrap();
        assert!(kept.semantic.is_none());
        let same = TasteProfile::from_scores(
            &library,
            TasteScores::default(),
            profile.semantic.clone(),
            &opts,
        )
        .await
        .unwrap();
        assert!(same.semantic.is_some());

        // The stand-in's hash vectors do not group by meaning: one centroid.
        let stand_in = RecommendOptions {
            vectors: VectorSource::stand_in(),
            ..RecommendOptions::default()
        };
        let none = TasteSimilarity::load(&library, &profile, &stand_in, &all, &[])
            .await
            .unwrap();
        assert!(none.fits.is_empty());
    }

    /// A title found by browsing a genre ranks by its fit, not by how many
    /// liked labels it carries, and one that fits nothing is off taste,
    /// unless the taste is too thin to say so.
    #[tokio::test]
    async fn a_browsed_title_ranks_by_its_fit_not_its_labels() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let space = bookclerk_library::VectorSpace {
            model: "@embedder/browsed".into(),
            revision: "r1".into(),
            packs: String::new(),
        };
        let browsed = |title: &str, genres: &str| {
            let mut c = crate::candidates::hit_to_candidate(
                "audible",
                bookclerk_source::CatalogHit {
                    product_id: title.replace(' ', "-"),
                    title: title.into(),
                    ..Default::default()
                },
            );
            c.categories = Some(genres.into());
            c.starter_genre = Some("Action and Adventure".into());
            c
        };
        let fits = browsed("The Lost Ranger", "Action & Adventure; Westerns");
        let labels = browsed(
            "Trapped in a Dating Sim",
            "Literature & Fiction; Science Fiction & Fantasy; Action & Adventure; Fantasy",
        );
        let unmeasured = browsed("Not Embedded Yet", "Action & Adventure");
        // Close to the taste, and related to a book of it, but for children.
        let mut childrens = browsed("Tree House", "Children's Audiobooks");
        childrens.starter_genre = None;
        childrens.authors = Some("Liked Author".into());
        childrens.seed_title = Some("Ring of Fire I".into());
        childrens.origin = "audible related to “Ring of Fire I”".into();
        let rows: Vec<(String, Vec<u8>)> = [
            (&fits, [1.0, 0.0]),
            (&labels, [0.0, 1.0]),
            (&childrens, [1.0, 0.0]),
        ]
        .into_iter()
        .map(|(c, vector)| {
            let hash = text_hash(&candidate_text(c));
            (hash, crate::embed::vector_to_bytes(&vector))
        })
        .collect();
        let new: Vec<bookclerk_library::NewVector<'_>> = rows
            .iter()
            .map(|(hash, bytes)| bookclerk_library::NewVector {
                target_id: hash,
                vector: bytes,
                text_hash: hash,
            })
            .collect();
        library
            .put_vectors(bookclerk_library::VECTOR_KIND_TEXT, &space, 2, &new)
            .await
            .unwrap();
        let liked = [
            "literature & fiction",
            "science fiction & fantasy",
            "action & adventure",
            "fantasy",
        ];
        let opts = RecommendOptions {
            vectors: VectorSource::new(space.clone(), None),
            include_purchase_hints: false,
            ..RecommendOptions::default()
        };
        for (works, settled) in [(5, true), (4, false)] {
            let mut semantic = SemanticProfile::measured(&space, &[(&[1.0, 0.0], 1.0, 0.0, 1.0)]);
            semantic.axes[0].members = (0..works)
                .map(|at| crate::taste_profile::ProfileMember {
                    work_id: format!("work-{at}"),
                    weight: 1.0,
                    evidence: Vec::new(),
                    also: Vec::new(),
                    built_with: None,
                })
                .collect();
            let recs = rank_candidates(
                &library,
                &SourceRegistry::new(),
                &ShelfLanguages::Only(std::collections::BTreeSet::from([String::from("en")])),
                TasteToRank {
                    scores: TasteScores {
                        liked_categories: liked.map(|genre| (genre.to_string(), 500.0)).into(),
                        childrens_share: Some(0.02),
                        // Not enough to put a children's book on these rows.
                        liked_authors: HashMap::from([("liked author".to_string(), 9.0)]),
                        ..TasteScores::default()
                    },
                    semantic: Some(semantic),
                    wishes: &[],
                },
                vec![
                    labels.clone(),
                    unmeasured.clone(),
                    fits.clone(),
                    childrens.clone(),
                ],
                &opts,
            )
            .await
            .unwrap()
            .recommendations;
            let ranked: Vec<(&str, bool)> = recs
                .iter()
                .map(|r| (r.title.as_str(), r.off_taste))
                .collect();
            let tree_house = ranked
                .iter()
                .position(|(title, _)| *title == "Tree House")
                .unwrap();
            assert_eq!(ranked[tree_house].1, settled, "{works} works");
            // A taste still being found out measures it as any other.
            assert_eq!(tree_house < 2, !settled, "{ranked:?}");
            let ranked: Vec<(&str, bool)> = ranked
                .into_iter()
                .filter(|(title, _)| *title != "Tree House")
                .collect();
            assert_eq!(
                ranked,
                [
                    ("The Lost Ranger", false),
                    ("Not Embedded Yet", false),
                    ("Trapped in a Dating Sim", settled),
                ],
                "{works} works"
            );
        }
    }

    /// The same text scores the same in a ranking of 11, of 12 and of
    /// 40, and beside texts of any composition; a taste without axes in a
    /// model's space (no seed, one seed, or seeds that share no interest)
    /// gets no similarity points in any of them.
    #[tokio::test]
    async fn a_texts_similarity_does_not_depend_on_the_pool() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let model = bookclerk_library::VectorSpace {
            model: "@embedder/pool".into(),
            revision: "r1".into(),
            packs: String::new(),
        };
        let hash_space = VectorSource::stand_in().space;
        // The candidate, then others: `near` like it, `far` unlike it.
        let name = |kind: &str, at: usize| format!("{kind} {at}");
        let mut texts: Vec<(String, [f32; 4])> = vec![("candidate".into(), [0.9, 0.1, 0.0, 0.0])];
        for at in 0..40 {
            texts.push((name("near", at), [0.8, 0.2, 0.0, 0.0]));
            texts.push((name("far", at), [0.0, 0.1, 0.9, 0.2]));
        }
        for space in [&model, &hash_space] {
            let rows: Vec<(String, Vec<u8>)> = texts
                .iter()
                .map(|(text, vector)| (text_hash(text), crate::embed::vector_to_bytes(vector)))
                .collect();
            let new: Vec<bookclerk_library::NewVector<'_>> = rows
                .iter()
                .map(|(hash, bytes)| bookclerk_library::NewVector {
                    target_id: hash,
                    vector: bytes,
                    text_hash: hash,
                })
                .collect();
            library
                .put_vectors(bookclerk_library::VECTOR_KIND_TEXT, space, 4, &new)
                .await
                .unwrap();
        }
        let profile =
            |seed_centroid: Option<Vec<f32>>, semantic: Option<SemanticProfile>| TasteProfile {
                liked_authors: HashMap::new(),
                liked_narrators: HashMap::new(),
                liked_categories: HashMap::new(),
                childrens_share: None,
                series_affinity: HashMap::new(),
                dramatisations: HeldDramatisations::default(),
                seed_centroid,
                semantic,
            };
        // Pools of the candidate and 10, 11 or 39 others, all like it,
        // all unlike it, or half of each.
        let pools: Vec<Vec<String>> = [11usize, 12, 40]
            .into_iter()
            .flat_map(|size| {
                let others = size - 1;
                let of = move |kind: &'static str| {
                    std::iter::once(String::from("candidate"))
                        .chain((0..others).map(move |at| format!("{kind} {at}")))
                        .collect::<Vec<String>>()
                };
                let mixed = std::iter::once(String::from("candidate"))
                    .chain((0..others).map(|at| {
                        let kind = if at % 2 == 0 { "near" } else { "far" };
                        format!("{kind} {at}")
                    }))
                    .collect::<Vec<String>>();
                [of("near"), of("far"), mixed]
            })
            .collect();
        let in_model = RecommendOptions {
            vectors: VectorSource::new(model.clone(), None),
            ..RecommendOptions::default()
        };
        let in_stand_in = RecommendOptions {
            vectors: VectorSource::stand_in(),
            ..RecommendOptions::default()
        };

        // No evidence, one seed (the centroid is that seed) and a few
        // seeds with no axis between them: nothing is similar in a
        // model's space, in any pool.
        let one_seed = vec![1.0, 0.0, 0.0, 0.0];
        let scattered = vec![0.5, 0.5, 0.5, 0.5];
        for tiny in [
            profile(None, None),
            profile(Some(one_seed.clone()), None),
            profile(Some(scattered), None),
        ] {
            for pool in &pools {
                let similarity = TasteSimilarity::load(&library, &tiny, &in_model, pool, &[])
                    .await
                    .unwrap();
                for text in pool {
                    assert_eq!(similarity.boost(text), None, "{text} of {}", pool.len());
                    assert_eq!(similarity.person_share(text), None);
                }
            }
        }

        // A taste with an axis, and the stand-in's one centroid: the
        // candidate scores, and scores the same in every pool.
        let with_axis = profile(
            Some(one_seed.clone()),
            Some(SemanticProfile::measured(
                &model,
                &[(&[1.0, 0.0, 0.0, 0.0], 1.0, 0.0, 1.0)],
            )),
        );
        for (taste, opts) in [
            (&with_axis, &in_model),
            (&profile(Some(one_seed), None), &in_stand_in),
        ] {
            let alone = TasteSimilarity::load(&library, taste, opts, &pools[0][..1], &[])
                .await
                .unwrap()
                .boost("candidate");
            assert!(alone.is_some());
            for pool in &pools {
                let similarity = TasteSimilarity::load(&library, taste, opts, pool, &[])
                    .await
                    .unwrap();
                assert_eq!(similarity.boost("candidate"), alone, "{}", pool.len());
                assert_eq!(similarity.boost("far 1"), None);
            }
        }
    }

    #[test]
    fn wish_count_dominates_taste_in_combined_score() {
        // Strong taste, single wish vs weak taste, two wishes.
        let solo = combine_wishlist_score(25.0, 1);
        let duo = combine_wishlist_score(5.0, 2);
        assert!(
            duo > solo,
            "two wishers should outrank one even with weaker taste ({duo} vs {solo})"
        );
        // Equal wish counts: taste breaks the tie.
        assert!(combine_wishlist_score(12.0, 2) > combine_wishlist_score(3.0, 2));
        assert_eq!(combine_wishlist_score(0.0, 1), WISH_COUNT_WEIGHT);
    }

    #[test]
    fn parse_series_index_variants() {
        assert_eq!(parse_series_index(Some("1")), Some(1.0));
        assert_eq!(parse_series_index(Some("1.5")), Some(1.5));
        assert_eq!(parse_series_index(Some("Book 3")), Some(3.0));
        assert_eq!(parse_series_index(Some("02")), Some(2.0));
        assert_eq!(parse_series_index(Some("")), None);
        assert_eq!(parse_series_index(None), None);
    }

    #[test]
    fn series_completion_boosts_next_and_listening() {
        let mut affinity = HashMap::new();
        affinity.insert(
            String::from("mistborn"),
            SeriesAffinity {
                owned_count: 2,
                finished_count: 1,
                listening_count: 2,
                active_listening: true,
                active_listen_weight: 3.0,
                listen_engagement_sum: 6.0,
                max_owned_index: Some(2.0),
                ..SeriesAffinity::default()
            },
        );
        let mut score = 1.0;
        let mut reasons = Vec::new();
        let mut categories = Vec::new();
        apply_series_completion_score(
            &Some(String::from("Mistborn")),
            Some("3"),
            &affinity,
            &mut score,
            &mut reasons,
            &mut categories,
        );
        assert!(categories.iter().any(|c| c == "finish_series"));
        assert!(categories.iter().any(|c| c == "keep_listening"));
        assert!(
            score > 20.0,
            "expected strong completion+listening score, got {score}"
        );
        assert!(reasons.iter().any(|r| r.contains("complete series")));
        assert!(reasons.iter().any(|r| r.contains("next book")));
        assert!(reasons
            .iter()
            .any(|r| r.contains("actively being listened")));
        assert!(reasons.iter().any(|r| r.contains("multiple books")));
    }

    #[test]
    fn listening_engagement_scales_with_hours_not_just_percent() {
        use crate::listening::ListeningSignal;

        fn row(
            progress: Option<f64>,
            current_time_seconds: Option<f64>,
            duration_seconds: Option<f64>,
            is_finished: bool,
        ) -> ListeningSignal {
            ListeningSignal {
                identity_id: None,
                provider: String::from("abs"),
                external_user_id: String::from("u1"),
                work_id: None,
                authors: None,
                progress,
                current_time_seconds,
                duration_seconds,
                is_finished,
                last_listened_at: None,
            }
        }

        // Same 50% completion — long title (15 h in) must beat short (1.5 h in).
        let half_of_long = listening_engagement(&row(
            Some(0.5),
            Some(15.0 * 3600.0),
            Some(30.0 * 3600.0),
            false,
        ));
        let half_of_short = listening_engagement(&row(
            Some(0.5),
            Some(1.5 * 3600.0),
            Some(3.0 * 3600.0),
            false,
        ));
        assert!(
            half_of_long > half_of_short * 1.5,
            "hours should dominate percent: long={half_of_long} short={half_of_short}"
        );

        let finished_short = listening_engagement(&row(
            Some(1.0),
            Some(3.0 * 3600.0),
            Some(3.0 * 3600.0),
            true,
        ));
        let finished_long = listening_engagement(&row(
            Some(1.0),
            Some(30.0 * 3600.0),
            Some(30.0 * 3600.0),
            true,
        ));
        assert!(
            finished_long > finished_short,
            "longer finished titles should weigh more: long={finished_long} short={finished_short}"
        );

        // A deep listen on a long book should outrank finishing a short one.
        assert!(
            half_of_long > finished_short,
            "15h into a long book > finishing a 3h book: half_long={half_of_long} fin_short={finished_short}"
        );

        let none = listening_engagement(&row(None, None, None, false));
        assert_eq!(none, 0.0);
    }

    #[test]
    fn a_follow_is_found_in_any_part_of_a_merged_origin() {
        assert!(from_a_follow("you follow The Expanse"));
        assert!(from_a_follow(
            "libro related to “Dune”; you follow The Expanse"
        ));
        assert!(!from_a_follow("libro popular in Fantasy"));
        assert!(!from_a_follow("libro related to “you follow”"));
    }
}
