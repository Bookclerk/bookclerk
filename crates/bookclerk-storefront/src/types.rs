//! Shared DTOs for content-source auth, scan, fetch, and catalog APIs.
//!
//! # Audience
//!
//! Storefront guests and the host, which share these types across the plugin
//! ABI (see [`crate::abi`]).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::money::OfferTerms;

/// One allowed value for a [`SourceConfigOption`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigOptionValue {
    /// Stored setting value (`high`, `m4b`, `web`, …).
    pub id: &'static str,
    /// Operator-facing display name for this choice in Settings / CLI help.
    pub label: &'static str,
}

/// One source-native setting a storefront declares for its plugin instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceConfigOption {
    /// Setting key in the plugin instance document (`bitrate`, `container`, `access`).
    pub key: &'static str,
    /// Operator-facing display name for this knob in Settings.
    pub label: &'static str,
    /// Closed set of allowed wire values for [`Self::key`].
    pub values: &'static [ConfigOptionValue],
}

/// Account discovered or created by a content source.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceAccount {
    /// Stable account id stored in the library (often email or store user id).
    pub account_id: String,
    /// Canonical plugin id (`audible`, `libro`, …).
    pub source: String,
    /// Store marketplace / region code (`us`, `uk`, …).
    pub marketplace: String,
    /// Optional operator-facing nickname for CLI / UI selection.
    pub label: Option<String>,
    /// When false, scheduled / bare scans skip this account (explicit
    /// `--account` still includes it).
    pub scan_enabled: bool,
}

/// Options for interactive / CLI login.
#[derive(Debug, Clone, Default)]
pub struct LoginOptions {
    /// Target marketplace / region for login (`us`, `uk`, …); empty = plugin default.
    pub marketplace: String,
    /// Optional nickname stored with the new account credentials.
    pub label: Option<String>,
    /// Email/password sources; ignored for OAuth.
    pub email: Option<String>,
    /// Email/password sources; ignored for OAuth.
    pub password: Option<String>,
    /// When true, overwrite an existing credential blob for the same account.
    pub force: bool,
    /// Where the host serves a browser sign-in on the library's own origin;
    /// `None` when it cannot serve one (the CLI, a password login).
    pub sign_in: Option<SignInRoute>,
    /// The operator pastes the store's redirect URL back instead of the host
    /// serving the sign-in.
    pub external: bool,
    /// Pre-supplied OAuth redirect URL (with [`Self::external`]).
    pub response_url: Option<String>,
    /// Emit a terminal QR for the authorize URL when the source supports it.
    pub show_qr: bool,
    /// Seconds a browser sign-in may take to complete (source-defined default when `None`).
    pub timeout_secs: Option<u64>,
    /// Store-specific knobs (`audible_username`, `ascii_qr`, …). Guests may ignore unknowns.
    pub extra: serde_json::Value,
}

/// Options for the host's `ContentSource::import_credentials`.
#[derive(Debug, Clone, Default)]
pub struct ImportCredentialsOptions {
    /// Treat input as classic Libation `AccountsSettings.json`.
    pub libation_accounts: bool,
    /// Import mkb79 / audible-cli legacy auth JSON.
    pub mkb79: bool,
    /// Destination display label / filename stem.
    pub label: Option<String>,
    /// Overwrite an existing credential.
    pub force: bool,
}

/// Where the host serves one browser sign-in ([`LoginOptions::sign_in`]).
///
/// Every request under `path` on the library's own origin goes to the
/// storefront's `loginRequest`, so the sign-in works wherever the browser
/// reaches the library.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignInRoute {
    /// Path prefix such as `/api/portal/sign-in/<token>`: starts with `/`,
    /// no trailing slash, ends in a token of 128 random bits.
    pub path: String,
    /// The library's pinned public origin (`https://books.example.com`),
    /// when the operator set one.
    pub origin: Option<String>,
}

/// One browser request under a [`SignInRoute`], as the host forwards it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignInHttpRequest {
    /// Request method (`GET`, `POST`, ...).
    pub method: String,
    /// Path and query in origin form, starting with the route's path.
    pub target: String,
    /// Header fields left after the host removed credentials, `host`,
    /// hop-by-hop and forwarding fields.
    pub headers: Vec<(String, String)>,
    /// Request body; empty when none.
    pub body: Vec<u8>,
}

/// The storefront's answer to one [`SignInHttpRequest`], before the host
/// filters its headers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SignInHttpResponse {
    /// HTTP status code.
    pub status: u16,
    /// Header fields as the storefront sent them.
    pub headers: Vec<(String, String)>,
    /// Response body.
    pub body: Vec<u8>,
    /// True when the browser has nothing left to do: the host then serves
    /// its own finish page in place of `headers` and `body`.
    pub finished: bool,
    /// Forms for the host to write in place of `headers` and `body`; it
    /// accepts at most one.
    pub form: Vec<bookclerk_plugin_abi::SignInForm>,
}

/// Progress events for interactive OAuth login (portal / CLI).
#[derive(Debug, Clone)]
pub enum OAuthProgress {
    /// Browser URL the person should open (optional pre-rendered QR text).
    LoginUrl {
        /// A path under [`LoginOptions::sign_in`] on the library's origin,
        /// or an absolute `https://` URL of the provider's page.
        url: String,
        /// Optional pre-rendered QR text for terminal UIs.
        qr: Option<String>,
        /// The storefront's sign-in session, which names the browser
        /// requests the host forwards to it; `None` for a sign-in the host
        /// does not serve.
        session_id: Option<String>,
    },
    /// Login finished; credentials are persisted for `account_id`.
    Completed {
        /// Account id stored after a successful login.
        account_id: String,
    },
}

/// How a scan's account names pick accounts ([`ScanOptions::accounts`]).
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum AccountMatch {
    /// A name matches an account's id or its label, ignoring ASCII case:
    /// what a person types.
    #[default]
    IdOrLabel,
    /// A name matches only the account with exactly that id. A scan of
    /// every account plans these, so a label that equals another account's
    /// id never makes two jobs reach one account.
    ExactId,
}

impl AccountMatch {
    /// True when `name` picks the account with `account_id` and `label`.
    #[must_use]
    pub fn matches(self, name: &str, account_id: &str, label: Option<&str>) -> bool {
        match self {
            Self::IdOrLabel => {
                account_id.eq_ignore_ascii_case(name)
                    || label.is_some_and(|label| label.eq_ignore_ascii_case(name))
            }
            Self::ExactId => account_id == name,
        }
    }

    /// True for the default ([`AccountMatch::IdOrLabel`]); lets a stored
    /// job leave the field out.
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::IdOrLabel
    }
}

/// Options for a library scan.
#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// Limit to specific account nicknames / ids.
    pub accounts: Vec<String>,
    /// How [`Self::accounts`] picks accounts.
    pub account_match: AccountMatch,
    /// Upstream library page size (titles per HTTP page; default 50).
    pub page_size: u32,
    /// Import podcast episodes — consumed by plugins that support it.
    pub import_episodes: bool,
    /// Import catalog Plus / non-owned titles — consumed by plugins that support it.
    pub import_plus_titles: bool,
    /// Cooperative cancel checked between sources and pages.
    pub cancel: Option<Arc<AtomicBool>>,
}

impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            accounts: Vec::new(),
            account_match: AccountMatch::IdOrLabel,
            page_size: 50,
            import_episodes: true,
            import_plus_titles: true,
            cancel: None,
        }
    }
}

impl ScanOptions {
    /// True when a job fence asked this scan to stop.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::SeqCst))
    }
}

/// Summary of a scan run.
#[derive(Debug, Clone, Default)]
pub struct ScanSummary {
    /// Number of accounts successfully scanned in this run.
    pub accounts: usize,
    /// Library rows inserted or updated.
    pub books_upserted: usize,
    /// Upstream library pages fetched across all accounts.
    pub pages: u32,
    /// Accounts skipped because [`crate::SourceAccount::scan_enabled`] was false.
    pub skipped_disabled: usize,
    /// Titles the storefronts reported gone from their accounts (delta
    /// passes). Counted only; holdings are not removed yet.
    pub removed: usize,
    /// Plugin keys skipped because more than one instance is registered.
    ///
    /// Other sources in the same scan still run. Accounts stay keyed by
    /// storefront id, so those keys are not scanned twice.
    pub warnings: Vec<String>,
}

impl ScanSummary {
    /// Merge another source's summary into this one.
    pub fn merge(&mut self, other: &Self) {
        self.accounts += other.accounts;
        self.books_upserted += other.books_upserted;
        self.pages += other.pages;
        self.skipped_disabled += other.skipped_disabled;
        self.removed += other.removed;
        self.warnings.extend(other.warnings.iter().cloned());
    }
}

/// One DRM-free audio part (chapter file or single book).
#[derive(Debug, Clone)]
pub struct PlainAudioPart {
    /// Absolute path to a clear (DRM-free) audio file on disk.
    pub path: PathBuf,
    /// Optional chapter / part title for packaging and metadata.
    pub title: Option<String>,
    /// Duration in milliseconds when known.
    pub duration_ms: Option<u64>,
}

/// DRM-free fetch result. Sources that use DRM decrypt inside the plugin and
/// return clear media here — the host never sees ciphertext or keys.
#[derive(Debug, Clone)]
pub struct PlainFetch {
    /// Ordered clear audio parts (single file or per-chapter downloads).
    pub parts: Vec<PlainAudioPart>,
    /// Pre-built M4B from the store / plugin when available.
    pub m4b_path: Option<PathBuf>,
    /// Absolute path to a downloaded cover image when available.
    pub cover_path: Option<PathBuf>,
    /// Chapter titles paired with start offsets in milliseconds.
    pub chapters: Vec<(String, u64)>,
    /// What `chapters` marks: literary chapters, track boundaries, or
    /// unknown.
    pub chapter_kind: ChapterKind,
    /// The title's companion PDF as the guest handed it over, or why it did
    /// not arrive; `None` when the store has none or it was not asked for.
    pub companion_pdf: Option<FetchedPdf>,
    /// The store's own records of the title the guest handed back, stored
    /// beside the audio as they are.
    pub store_records: StoreRecords,
    /// How much of the store's own timeline the guest cut from this audio
    /// (a brand intro and outro), zero when nothing was cut; `None` for
    /// audio that did not come from a store fetch (a library's copy), whose
    /// cut was recorded when the store's audio was first stored.
    pub timeline_cut: Option<TimelineCut>,
}

/// How the companion PDF of a fetched title came out. The guest downloads it
/// under its own network grant; the host never opens an address a guest
/// names. A PDF that did not arrive never fails the audio it came with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchedPdf {
    /// The PDF, on disk.
    File(PathBuf),
    /// The PDF could not be downloaded, did not fit, or is no PDF; the
    /// value says why.
    Failed(String),
    /// The store asked the account to slow down, for this long when it
    /// said.
    RateLimited(Option<Duration>),
}

/// The longest cut [`TimelineCut::bounded`] accepts at either end: brand
/// audio runs seconds, so anything longer is not a cut the host can trust.
pub const MAX_TIMELINE_CUT_MS: u64 = 10 * 60 * 1000;

/// How much of the store's own timeline a fetch cut from the start and end
/// of the audio it handed back. A position on the audio is `lead_in_ms`
/// earlier than the same moment on the store's timeline.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TimelineCut {
    /// Milliseconds cut from the start (a brand intro).
    pub lead_in_ms: u64,
    /// Milliseconds cut from the end (a brand outro).
    pub tail_ms: u64,
}

impl TimelineCut {
    /// The cut a guest reported, each end kept only when it is at most
    /// [`MAX_TIMELINE_CUT_MS`] (else 0, as if nothing was cut there).
    ///
    /// # Arguments
    ///
    /// * `lead_in_ms` - What the guest says it cut from the start.
    /// * `tail_ms` - What the guest says it cut from the end.
    #[must_use]
    pub fn bounded(lead_in_ms: u64, tail_ms: u64) -> Self {
        let keep = |ms: u64| if ms <= MAX_TIMELINE_CUT_MS { ms } else { 0 };
        Self {
            lead_in_ms: keep(lead_in_ms),
            tail_ms: keep(tail_ms),
        }
    }

    /// Whether nothing was cut.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.lead_in_ms == 0 && self.tail_ms == 0
    }
}

/// Store-side files about a fetched title that the host stores beside the
/// audio without parsing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoreRecords {
    /// The store's catalog record of the title, as JSON
    /// (`<name>.metadata.json`), when it was asked for.
    pub catalog_record: Option<PathBuf>,
    /// The account's clips, notes and bookmarks for the title, as JSON
    /// (`<name>.clips.json`), when they were asked for.
    pub annotations: Option<PathBuf>,
}

/// Result of fetching a title for acquire (always clear media).
///
/// Historically a dual Encrypted/Plain enum; DRM is plugin-owned now, so this
/// is an alias of [`PlainFetch`]. Prefer `PlainFetch` in new code.
pub type SourceFetch = PlainFetch;

/// Neutral catalog / candidate hit (no store crate types).
///
/// Identity fields are required; bibliographic extras and list price are filled
/// when a storefront’s search/expand payload already includes them (avoids a
/// second Audnexus / purchase-hint round-trip for Discover detail).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CatalogHit {
    /// Store-native product / title id (ASIN, ISBN, UUID, …).
    pub product_id: String,
    /// Display title for the work.
    pub title: String,
    /// Canonical storefront product URL when available.
    pub url: Option<String>,
    /// Public cover image URL when the storefront provides one.
    #[serde(default)]
    pub cover_url: Option<String>,
    /// How this was found (`related`, `series`, `author`, `search`, `top_deals`, …).
    #[serde(default)]
    pub origin: String,
    /// Subtitle / secondary title line when the storefront provides one.
    #[serde(default)]
    pub subtitle: Option<String>,
    /// Marketing / synopsis text from the storefront.
    #[serde(default)]
    pub description: Option<String>,
    /// Publisher imprint name when known.
    #[serde(default)]
    pub publisher: Option<String>,
    /// Runtime in whole minutes when the storefront reports duration.
    #[serde(default)]
    pub length_minutes: Option<i64>,
    /// ISO-8601 / store release date string when known.
    #[serde(default)]
    pub published_at: Option<String>,
    /// Genre labels as the host stores them for now: each path's pieces
    /// joined with `" > "`, paths joined with `"; "` (see
    /// [`bookclerk_plugin_abi::genre_labels`]). Filled from [`Self::genres`]
    /// when a hit crosses the plugin boundary; plugins set `genres` instead.
    #[serde(default)]
    pub categories: Option<String>,
    /// Genre label paths as the storefront gives them, ladders whole and
    /// never mapped. Plugins fill this; the host reads [`Self::categories`].
    #[serde(skip)]
    pub genres: Vec<bookclerk_plugin_abi::GenreLabel>,
    /// Content language (BCP-47 or storefront display name).
    #[serde(default)]
    pub language: Option<String>,
    /// What someone without an account at the store pays, from the same
    /// catalog payload, in minor units.
    #[serde(default)]
    pub price_cents: Option<i64>,
    /// ISO 4217 currency code for [`Self::price_cents`] when priced.
    #[serde(default)]
    pub currency: Option<String>,
    /// Pre-formatted price string for UI (e.g. `$14.95`).
    #[serde(default)]
    pub price_label: Option<String>,
    /// What a member pays, in minor units, when the storefront tells it
    /// apart from [`Self::price_cents`].
    #[serde(default)]
    pub member_price_cents: Option<i64>,
    /// Pre-formatted member price.
    #[serde(default)]
    pub member_price_label: Option<String>,
    /// Community overall rating (0–5) when the storefront returned it.
    #[serde(default)]
    pub rating_overall: Option<f64>,
    /// Number of star ratings backing [`Self::rating_overall`] when known.
    #[serde(default)]
    pub rating_count: Option<i64>,
    /// Community rating of the narration alone (0–5) when the storefront
    /// rates it apart.
    #[serde(default)]
    pub rating_performance: Option<f64>,
    /// Community rating of the story alone (0–5) when the storefront rates
    /// it apart.
    #[serde(default)]
    pub rating_story: Option<f64>,
    /// Number of written customer reviews when known.
    #[serde(default)]
    pub review_count: Option<i64>,
    /// `Some(true)` when the storefront marks the title abridged; `Some(false)`
    /// for unabridged; `None` when unknown.
    #[serde(default)]
    pub is_abridged: Option<bool>,
    /// `Some(true)` when the storefront marks the edition explicit (adult)
    /// content; `Some(false)` when it marks it clean; `None` when unknown.
    #[serde(default)]
    pub is_explicit: Option<bool>,
    /// Kind of work the hit is.
    #[serde(default)]
    pub work_kind: crate::records::WorkKind,
    /// How the work is realised in this edition.
    #[serde(default)]
    pub expression_kind: crate::records::ExpressionKind,
    /// Form of this edition; print and ebook hits are never acquired.
    #[serde(default)]
    pub media_kind: crate::records::MediaKind,
    /// External identifiers (ISBN, ASIN, OpenLibrary ids).
    #[serde(default)]
    pub identifiers: Vec<crate::records::Identifier>,
    /// Credited contributors in billing order.
    #[serde(default)]
    pub credits: Vec<crate::records::Credit>,
    /// Series the work belongs to.
    #[serde(default)]
    pub series_entries: Vec<crate::records::SeriesEntry>,
    /// Product id of the parent podcast show, for a podcast episode.
    #[serde(default)]
    pub parent_product_id: Option<String>,
    /// The storefront's own 1-based rank for a catalog search hit across all
    /// result pages (see [`CatalogSearchOpts::rank_hint`]); `None` when the
    /// store does not rank its results. Catalog search merges stores by it.
    #[serde(default)]
    pub rank_hint: Option<u32>,
    /// Public `https` URL of a short audio sample the storefront offers for
    /// this edition; `None` when it has none. The host plays it through a
    /// same-origin path, never by handing the URL to a client.
    #[serde(default)]
    pub sample_url: Option<String>,
    /// The regular price of a sale, and the price in credits.
    #[serde(default, flatten)]
    pub terms: OfferTerms,
}

impl CatalogHit {
    /// Decode HTML entities in human-readable metadata fields.
    ///
    /// Storefronts (notably Libro.fm) sometimes return `Memory&#39;s Blade`-style
    /// titles; normalize before discover merge / UI display.
    ///
    /// No-op (no allocations) when no field contains `&`.
    #[must_use]
    pub fn decode_html_entities(mut self) -> Self {
        crate::text::decode_html_entities_in_place(&mut self.title);
        crate::records::decode_html_entities(&mut self.credits, &mut self.series_entries);
        crate::text::decode_html_entities_opt_in_place(&mut self.subtitle);
        crate::text::decode_html_entities_opt_in_place(&mut self.description);
        crate::text::decode_html_entities_opt_in_place(&mut self.publisher);
        crate::text::decode_html_entities_opt_in_place(&mut self.categories);
        for piece in self
            .genres
            .iter_mut()
            .flat_map(|label| label.path.iter_mut())
        {
            crate::text::decode_html_entities_in_place(&mut piece.name);
        }
        crate::text::decode_html_entities_in_place(&mut self.origin);
        crate::text::decode_html_entities_opt_in_place(&mut self.price_label);
        crate::text::decode_html_entities_opt_in_place(&mut self.member_price_label);
        // Identifiers / URLs are left alone (must stay wire-exact).
        self
    }

    /// Author names joined for the flat view; `None` when none is credited.
    #[must_use]
    pub fn authors(&self) -> Option<String> {
        crate::records::joined_names(&self.credits, crate::records::CreditRole::Author)
    }

    /// Narrator names joined for the flat view; `None` when none is credited.
    #[must_use]
    pub fn narrators(&self) -> Option<String> {
        crate::records::joined_names(&self.credits, crate::records::CreditRole::Narrator)
    }

    /// Amazon ASIN when the hit carries one.
    #[must_use]
    pub fn asin(&self) -> Option<String> {
        crate::records::identifier_value(&self.identifiers, crate::records::IdentifierScheme::Asin)
    }

    /// ASIN for `marketplace`, falling back to an unscoped ASIN and then to
    /// any ASIN the hit carries.
    #[must_use]
    pub fn asin_in(&self, marketplace: &str) -> Option<String> {
        crate::records::asin_for_marketplace(&self.identifiers, marketplace)
    }

    /// ISBN when the hit carries one.
    #[must_use]
    pub fn isbn(&self) -> Option<String> {
        crate::records::identifier_value(&self.identifiers, crate::records::IdentifierScheme::Isbn)
    }

    /// Name of the first series the hit belongs to.
    #[must_use]
    pub fn series(&self) -> Option<String> {
        self.series_entries.first().map(|entry| entry.name.clone())
    }

    /// Position label in the first series the hit belongs to.
    #[must_use]
    pub fn series_index(&self) -> Option<String> {
        self.series_entries
            .first()
            .and_then(|entry| entry.position.clone())
    }
}

/// Seed for related / series / author expansion.
#[derive(Debug, Clone)]
pub struct ExpandSeed {
    /// Source id of the seed title (`chirp`, `audible`, …).
    pub source: String,
    /// Store-native product id of the owned / seed title.
    pub product_id: String,
    /// Display title used for related/series/author expansion queries.
    pub title: String,
    /// Author names from the seed library row.
    pub authors: Option<String>,
    /// Narrator names from the seed library row.
    pub narrators: Option<String>,
    /// Series name from the seed library row.
    pub series: Option<String>,
    /// Parent Audible series ASIN when known (from library metadata).
    pub series_asin: Option<String>,
    /// Amazon ASIN when known for Audible-related expansion.
    pub asin: Option<String>,
    /// ISBN when known for cross-store matching.
    pub isbn: Option<String>,
    /// Marketplace / catalog region (`us`, `uk`, …).
    pub region: String,
}

/// Which store entity an entity listing asks about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntityKind {
    /// A series, by the store's series id (`listSeries`).
    Series,
    /// A contributor, by the store's id for them (`listContributor`).
    Contributor,
}

impl EntityKind {
    /// Stored spelling (`series`, `contributor`).
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Series => "series",
            Self::Contributor => "contributor",
        }
    }

    /// Reads the stored spelling back; `None` for any other text.
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "series" => Some(Self::Series),
            "contributor" => Some(Self::Contributor),
            _ => None,
        }
    }
}

/// One page of a store's books for a series or contributor.
#[derive(Debug, Clone)]
pub struct EntityQuery {
    /// What is listed.
    pub kind: EntityKind,
    /// The store's own id for the series or contributor.
    pub store_id: String,
    /// The name the library knows it by; a hint only.
    pub name: Option<String>,
    /// For a contributor, the role being filled; a hint only.
    pub role: Option<crate::records::CreditRole>,
    /// Marketplace / catalog region (`us`, `uk`, …).
    pub region: String,
    /// 1-based page.
    pub page: u32,
    /// Books per page; 0 is the store's default.
    pub limit: u32,
}

/// A store's answer to an [`EntityQuery`].
#[derive(Debug, Clone, Default)]
pub struct EntityPage {
    /// False when the store does not know the id.
    pub found: bool,
    /// The store's text for the series or person.
    pub profile: bookclerk_plugin_abi::EntityProfile,
    /// The page's books in the store's order.
    pub hits: Vec<CatalogHit>,
    /// The next page to ask for, when there is one.
    pub next_page: Option<u32>,
    /// How many books the store lists for the entity, when it says.
    pub total: Option<u32>,
}

/// One page of a store feed to read (`readFeed`).
#[derive(Debug, Clone)]
pub struct FeedQuery {
    /// The feed's id, as the store's `listFeeds` declared it.
    pub feed_id: String,
    /// Marketplace / catalog region (`us`, `uk`, …); empty for the
    /// store's default.
    pub region: String,
    /// The cursor the previous page handed back; empty for the first page.
    pub cursor: String,
    /// Entries per page; 0 is the store's default.
    pub limit: u32,
}

/// One ranked book on a store feed.
#[derive(Debug, Clone)]
pub struct FeedHit {
    /// 1-based position on the list; ties share a rank.
    pub rank: u32,
    /// The position on the previous edition of the list, when the feed
    /// says.
    pub previous_rank: Option<u32>,
    /// How many editions of the list the book has been on, when the feed
    /// says.
    pub weeks_on_list: Option<u32>,
    /// The book, with whatever ids the feed carries.
    pub hit: CatalogHit,
}

/// A store's answer to a [`FeedQuery`], already validated.
#[derive(Debug, Clone, Default)]
pub struct FeedHits {
    /// The list's own date (`YYYY-MM-DD`), when the feed has one.
    pub list_date: Option<String>,
    /// The page's entries in rank order.
    pub entries: Vec<FeedHit>,
    /// The cursor for the next page; `None` on the last page.
    pub next_cursor: Option<String>,
}

/// URL + optional live price for one storefront edition.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SourcePurchaseHint {
    /// Store-native product id for the hinted edition.
    pub product_id: String,
    /// Display title when the storefront returns one with the hint.
    pub title: Option<String>,
    /// Deep link to buy / open the title on the storefront.
    pub url: Option<String>,
    /// Primary / best known sell price in minor units (prefer member
    /// when dual): cents for most currencies, whole yen for `JPY`.
    pub price_cents: Option<i64>,
    /// ISO 4217 currency code for the primary price.
    pub currency: Option<String>,
    /// Pre-formatted primary price string for UI.
    pub price_label: Option<String>,
    /// Non-member / list / retail price when the storefront shows dual pricing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_price_cents: Option<i64>,
    /// Pre-formatted non-member / list price for dual-price storefronts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_price_label: Option<String>,
    /// Member / subscriber price when distinct from list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_price_cents: Option<i64>,
    /// Pre-formatted member / subscriber price when distinct from list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub member_price_label: Option<String>,
    /// The regular price of a sale, and the price in credits.
    #[serde(default, flatten)]
    pub terms: OfferTerms,
}

impl SourcePurchaseHint {
    /// Decode HTML entities in human-readable fields (no-op when no `&`).
    #[must_use]
    pub fn decode_html_entities(mut self) -> Self {
        crate::text::decode_html_entities_opt_in_place(&mut self.title);
        crate::text::decode_html_entities_opt_in_place(&mut self.price_label);
        crate::text::decode_html_entities_opt_in_place(&mut self.list_price_label);
        crate::text::decode_html_entities_opt_in_place(&mut self.member_price_label);
        crate::text::decode_html_entities_opt_in_place(&mut self.terms.regular_price_label);
        self
    }
}

/// One priced listing a title search matched, with its catalog record.
///
/// A store answering a `PriceLookup::Title` query returns every listing the
/// search found, so the host can place each one in the library model (by
/// identifiers, credits and kinds) and keep only the recording it asked for.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PricedListing {
    /// The listing's catalog record: identifiers, credits, kinds, language.
    pub record: CatalogHit,
    /// Its purchase link and prices.
    pub hint: SourcePurchaseHint,
}

/// A store's answer to one purchase-hint query, with any title-search
/// records.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PricedAnswer {
    /// The store's own pick; `None` when it found nothing.
    pub hint: Option<SourcePurchaseHint>,
    /// Every priced listing a title search matched, for the host to place.
    /// Empty for identifier lookups and for stores that return no records.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<PricedListing>,
    /// The store did not finish looking this title up (it ran out of time,
    /// or its backend did not answer), so what is here may not be all it
    /// has: ask again rather than take the title for one it does not sell.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
}

impl PricedAnswer {
    /// The answer for a title the store did not get to, or did not answer
    /// for: no hint, no records, marked [`incomplete`](Self::incomplete).
    #[must_use]
    pub fn untried() -> Self {
        Self {
            incomplete: true,
            ..Self::default()
        }
    }

    /// Decode HTML entities in every hint and record (no-op when no `&`).
    #[must_use]
    pub fn decode_html_entities(self) -> Self {
        Self {
            hint: self.hint.map(SourcePurchaseHint::decode_html_entities),
            records: self
                .records
                .into_iter()
                .map(|priced| PricedListing {
                    record: priced.record.decode_html_entities(),
                    hint: priced.hint.decode_html_entities(),
                })
                .collect(),
            incomplete: self.incomplete,
        }
    }
}

impl From<Option<SourcePurchaseHint>> for PricedAnswer {
    fn from(hint: Option<SourcePurchaseHint>) -> Self {
        Self {
            hint,
            records: Vec::new(),
            incomplete: false,
        }
    }
}

/// Optional role / facet for the host's `ContentSource::search_catalog`.
///
/// Free-text Discover typeahead leaves this unset. Meta links (author, narrator,
/// series, genre) set it so storefronts that support scoped params (e.g. Audible
/// `author=` / `narrator=`) can return the right catalog slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogSearchField {
    /// Scope search to titles by this author.
    Author,
    /// Scope search to titles narrated by this person.
    Narrator,
    /// Scope search to titles in this series.
    Series,
    /// Scope search to this genre / category facet.
    Genre,
}

impl CatalogSearchField {
    /// Parse a wire / query-string value (`author`, `narrators`, …).
    #[must_use]
    pub fn from_wire(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "author" | "authors" => Some(Self::Author),
            "narrator" | "narrators" => Some(Self::Narrator),
            "series" => Some(Self::Series),
            "genre" | "genres" => Some(Self::Genre),
            _ => None,
        }
    }

    /// Serialize to the portal / query-string wire id.
    #[must_use]
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Author => "author",
            Self::Narrator => "narrator",
            Self::Series => "series",
            Self::Genre => "genre",
        }
    }
}

/// Sort mode for the host's `ContentSource::search_catalog`.
///
/// Storefronts that lack a matching upstream sort ignore this (caller merges).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogSearchSort {
    /// Storefront relevance ranking (default).
    #[default]
    Relevance,
    /// Audible `BestSellers` when available.
    Popularity,
    /// Audible `AvgRating` when available.
    Rating,
    /// Alphabetical by title (host or upstream).
    Title,
    /// Alphabetical by primary author (often host re-rank).
    Author,
    /// Catalog list/deal `price_cents` (host re-rank; sparse on some stores).
    Price,
    /// `length_minutes` (host re-rank).
    Length,
}

/// Ascending / descending for catalog search host re-rank.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogSortDir {
    /// Ascending order.
    Asc,
    /// Descending order (default for popularity / rating / price).
    #[default]
    Desc,
}

impl CatalogSortDir {
    /// Parse a wire / query-string direction (`asc` / `desc`; unknown → [`Self::Desc`]).
    #[must_use]
    pub fn from_wire(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "asc" | "ascending" => Self::Asc,
            _ => Self::Desc,
        }
    }

    /// Serialize to the portal / query-string wire id.
    #[must_use]
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Asc => "asc",
            Self::Desc => "desc",
        }
    }

    /// Default direction when the client omits `sort_dir`.
    #[must_use]
    pub fn default_for_sort(sort: CatalogSearchSort) -> Self {
        match sort {
            CatalogSearchSort::Title | CatalogSearchSort::Author | CatalogSearchSort::Length => {
                Self::Asc
            }
            CatalogSearchSort::Relevance
            | CatalogSearchSort::Popularity
            | CatalogSearchSort::Rating
            | CatalogSearchSort::Price => Self::Desc,
        }
    }
}

impl CatalogSearchSort {
    /// Parse a wire / query-string sort id (unknown → [`Self::Relevance`]).
    #[must_use]
    pub fn from_wire(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "popularity" | "bestsellers" | "best_sellers" => Self::Popularity,
            "rating" | "avgrating" | "avg_rating" => Self::Rating,
            "title" => Self::Title,
            "author" | "authors" => Self::Author,
            "price" => Self::Price,
            "length" | "runtime" | "duration" => Self::Length,
            _ => Self::Relevance,
        }
    }

    /// Serialize to the portal / query-string wire id.
    #[must_use]
    pub fn as_wire(self) -> &'static str {
        match self {
            Self::Relevance => "relevance",
            Self::Popularity => "popularity",
            Self::Rating => "rating",
            Self::Title => "title",
            Self::Author => "author",
            Self::Price => "price",
            Self::Length => "length",
        }
    }

    /// Audible `/1.0/catalog/products` `products_sort_by` value.
    #[must_use]
    pub fn audible_products_sort_by(self) -> &'static str {
        match self {
            Self::Relevance | Self::Price | Self::Length => "Relevance",
            Self::Popularity => "BestSellers",
            Self::Rating => "AvgRating",
            Self::Title => "Title",
            // No author sort upstream — keep relevance and let the host re-rank.
            Self::Author => "Relevance",
        }
    }

    /// Audible `/1.0/catalog/search` `sort` (`sort_option_id`) value.
    ///
    /// Prefer this endpoint for Discover keyword browse — `/catalog/products`
    /// keyword/title filters often omit major titles that still resolve by ASIN.
    #[must_use]
    pub fn audible_catalog_search_sort(self) -> &'static str {
        match self {
            Self::Relevance | Self::Author | Self::Price | Self::Length => "relevancerank",
            Self::Popularity => "popularity-rank",
            Self::Rating => "review-rank",
            Self::Title => "title-asc-rank",
        }
    }
}

/// Options for the host's `ContentSource::search_catalog`.
#[derive(Debug, Clone)]
pub struct CatalogSearchOpts {
    /// Free-text or facet search string.
    pub query: String,
    /// Marketplace / catalog region (`us`, `uk`, …); empty = plugin default.
    pub region: String,
    /// Maximum hits to return; `0` means [`DEFAULT_CATALOG_SEARCH_LIMIT`]
    /// (read it through [`CatalogSearchOpts::effective_limit`]).
    pub limit: usize,
    /// 1-based page index for storefronts that support paging (default 1).
    pub page: u32,
    /// Preferred upstream / merge sort.
    pub sort: CatalogSearchSort,
    /// When set, prefer storefront-native search for this facet.
    pub field: Option<CatalogSearchField>,
    /// Preferred content language (BCP-47 primary or display name); soft-prioritize.
    pub language: Option<String>,
}

/// Hits a storefront returns from one catalog search when the caller leaves
/// the limit at `0`.
pub const DEFAULT_CATALOG_SEARCH_LIMIT: usize = 20;

impl CatalogSearchOpts {
    /// The number of hits to return: [`CatalogSearchOpts::limit`], or
    /// [`DEFAULT_CATALOG_SEARCH_LIMIT`] when the caller left it at `0`.
    ///
    /// # Returns
    ///
    /// A hit count of at least 1.
    #[must_use]
    pub fn effective_limit(&self) -> usize {
        if self.limit == 0 {
            DEFAULT_CATALOG_SEARCH_LIMIT
        } else {
            self.limit
        }
    }

    /// 1-based rank of the hit at `index` on this search's page, counted
    /// across every page of [`Self::effective_limit`] hits (page 2 of 20-hit
    /// pages starts at 21).
    ///
    /// A storefront whose search order is meaningful for the requested sort
    /// stores it in [`CatalogHit::rank_hint`], so catalog search can merge
    /// stores without naming any of them. Saturates at `u32::MAX`.
    ///
    /// # Arguments
    ///
    /// * `index` - 0-based position of the hit within this page.
    ///
    /// # Returns
    ///
    /// The rank, never 0 (0 means unranked on the wire).
    #[must_use]
    pub fn rank_hint(&self, index: usize) -> u32 {
        let per_page = u32::try_from(self.effective_limit()).unwrap_or(u32::MAX);
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        self.page
            .max(1)
            .saturating_sub(1)
            .saturating_mul(per_page)
            .saturating_add(index)
            .saturating_add(1)
    }

    /// Stamps [`Self::rank_hint`] on each hit of one search page, in order.
    ///
    /// # Arguments
    ///
    /// * `hits` - The page's hits in the storefront's own order.
    pub fn stamp_rank_hints(&self, hits: &mut [CatalogHit]) {
        for (index, hit) in hits.iter_mut().enumerate() {
            hit.rank_hint = Some(self.rank_hint(index));
        }
    }
}

impl Default for CatalogSearchOpts {
    fn default() -> Self {
        Self {
            query: String::new(),
            region: String::new(),
            limit: 0,
            page: 1,
            sort: CatalogSearchSort::Relevance,
            field: None,
            language: None,
        }
    }
}

pub use bookclerk_plugin_abi::{ChapterKind, PriceLookup};

/// Options for the host's `ContentSource::purchase_hint`.
#[derive(Debug, Clone, Default)]
pub struct PurchaseHintOpts {
    /// Preferred store-native product id when already known.
    pub product_id: Option<String>,
    /// Title used to disambiguate when `product_id` is absent.
    pub title: Option<String>,
    /// Author names used to disambiguate catalog lookups.
    pub authors: Option<String>,
    /// Amazon ASIN used for Audible / cross-store hints.
    pub asin: Option<String>,
    /// ISBN used for cross-store hints.
    pub isbn: Option<String>,
    /// Marketplace / catalog region (`us`, `uk`, …); empty = plugin default.
    pub region: String,
    /// When true, resolve live price if the source can.
    pub with_price: bool,
    /// How the host asks the store to find the title (product id, exact
    /// ISBN or ASIN, or a title search that returns records);
    /// `Unspecified` leaves the store free to use any field.
    pub lookup: PriceLookup,
}

#[cfg(test)]
mod tests {
    use super::{CatalogHit, CatalogSearchOpts, DEFAULT_CATALOG_SEARCH_LIMIT};

    #[test]
    fn rank_hints_count_across_pages_from_one() {
        let first = CatalogSearchOpts {
            limit: 20,
            page: 1,
            ..CatalogSearchOpts::default()
        };
        assert_eq!(first.rank_hint(0), 1);
        let second = CatalogSearchOpts {
            page: 2,
            ..first.clone()
        };
        assert_eq!(second.rank_hint(0), 21);
        let zero_page = CatalogSearchOpts {
            page: 0,
            ..first.clone()
        };
        assert_eq!(zero_page.rank_hint(4), 5);
        let default_limit = CatalogSearchOpts {
            limit: 0,
            page: 3,
            ..CatalogSearchOpts::default()
        };
        let expected = u32::try_from(DEFAULT_CATALOG_SEARCH_LIMIT * 2 + 1).unwrap();
        assert_eq!(default_limit.rank_hint(0), expected);
        let huge = CatalogSearchOpts {
            page: u32::MAX,
            ..first.clone()
        };
        assert_eq!(huge.rank_hint(usize::MAX), u32::MAX);

        let mut hits = vec![CatalogHit::default(), CatalogHit::default()];
        second.stamp_rank_hints(&mut hits);
        let ranks: Vec<_> = hits.iter().map(|h| h.rank_hint).collect();
        assert_eq!(ranks, vec![Some(21), Some(22)]);
    }

    #[test]
    fn a_zero_limit_means_the_default_and_others_pass_through() {
        let unset = CatalogSearchOpts::default();
        assert_eq!(unset.limit, 0);
        assert_eq!(unset.effective_limit(), DEFAULT_CATALOG_SEARCH_LIMIT);
        let one = CatalogSearchOpts {
            limit: 1,
            ..CatalogSearchOpts::default()
        };
        assert_eq!(one.effective_limit(), 1);
        let many = CatalogSearchOpts {
            limit: 50,
            ..CatalogSearchOpts::default()
        };
        assert_eq!(many.effective_limit(), 50);
    }
}
