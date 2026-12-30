//! Netflix-style Discover shelves built from scored storefront candidates.

use std::collections::{HashMap, HashSet};

use crate::identity::recommendation_map_key;
use crate::recommend::Recommendation;

/// One horizontal Discover row (series to finish, more by author, …).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct DiscoverShelf {
    /// Stable identifier for this item.
    #[schema(example = "author:ursula-k-le-guin")]
    pub id: String,
    /// Display title as shown on the storefront or library card.
    #[schema(example = "More from Ursula K. Le Guin")]
    pub title: String,
    /// Optional subtitle when the catalog distinguishes it from the title.
    #[schema(example = "Because you’ve liked their work")]
    pub subtitle: Option<String>,
    /// Ordered collection of child entries for this response: the whole
    /// shelf when stored, the row (or one page of it) when read.
    pub items: Vec<Recommendation>,
    /// How many titles the whole shelf holds, as its See all page shows
    /// them; at least `items.len()`.
    #[serde(default)]
    #[schema(example = 42)]
    pub total: usize,
    /// The library works the heading is named from (a wished work, the
    /// works that made an author, narrator or genre liked), so a scoped
    /// read can drop the shelf once every one of them is hidden. Empty
    /// for a heading that names no work, or one also named by something
    /// that is not a library work (a listen with no work). Stored beside
    /// the feed and never sent to the page.
    #[serde(skip)]
    pub seeds: Vec<String>,
}

/// A shelf kind the operator can ignore (all offered by default).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct ShelfKindInfo {
    /// Stable kind id (`finish_series`, `author`, `genre`, `from_store`, …).
    #[schema(example = "finish_series")]
    pub id: String,
    /// Operator-visible label for this account or item.
    #[schema(example = "Finish these series")]
    pub label: String,
}

/// Full Discover page payload: ordered shelves of personalized candidates.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, Default, utoipa::ToSchema)]
pub struct DiscoverFeed {
    /// Ordered horizontal shelves that make up the Discover page.
    pub shelves: Vec<DiscoverShelf>,
    /// Catalog of shelf kinds for ignore prefs (empty `disabled_shelves` = all on).
    #[serde(default)]
    pub shelf_kinds: Vec<ShelfKindInfo>,
    /// Whether these are the caller's current shelves, set by the daemon's
    /// read of the stored feed. Absent in a stored feed and from the CLI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "ready")]
    pub state: Option<FeedState>,
    /// RFC 3339 time the shelves were ranked; absent while `state` is `preparing`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-11-06T00:30:00Z")]
    pub computed_at: Option<String>,
    /// Names what the caller may see, set by the daemon's read: it changes
    /// when the caller's scope or patron controls may have changed, or
    /// whether they see prices. Compare it for equality only. A page that
    /// keeps cards on screen replaces them when it differs from the one
    /// they were read under. Absent when there was nothing to recommend
    /// from, in a stored feed and from the CLI.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "scope-12:prices")]
    pub visibility: Option<String>,
}

/// How current a stored Discover feed is.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum FeedState {
    /// The stored shelves are current.
    Ready,
    /// Stored shelves are shown while a newer fetch or ranking is queued.
    Refreshing,
    /// No shelves are stored yet; a fetch is queued and the page shows placeholders.
    Preparing,
}

/// Taste context used to title and fill personalized shelves.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ShelfTaste {
    /// Lowercase author → (display name, weight).
    pub authors: HashMap<String, (String, f64)>,
    /// Lowercase narrator → (display name, weight).
    pub narrators: HashMap<String, (String, f64)>,
    /// Lowercase category/subject → (display name, weight).
    pub categories: HashMap<String, (String, f64)>,
    /// Seed title (lowercase) → authors on that seed (display).
    pub seed_authors_by_title: HashMap<String, Vec<String>>,
    /// Storefronts represented in the owned library (`audible`, `libro`, …).
    pub owned_sources: HashSet<String>,
    /// Titles on the subject's own open wishlist, newest first, that name
    /// the "Because you wishlisted" shelves.
    pub wish_titles: Vec<String>,
    /// Lowercase storefront ids the subject has an account with, compared
    /// at member price when a card is placed on a store shelf.
    pub linked_sources: HashSet<String>,
    /// The library works behind each heading the taste can name, keyed by
    /// `heading_key`: at most `HEADING_WORKS_CAP` per heading, the
    /// heaviest first. A heading also named by something that is not a
    /// library work has no entry, and is never dropped for its works.
    #[serde(default)]
    pub heading_works: HashMap<String, Vec<String>>,
}

/// Most works recorded behind one shelf heading. A heading drops only
/// when all of its recorded works are hidden, so a cut list can only drop
/// a heading too soon, never show one too long.
pub const HEADING_WORKS_CAP: usize = 32;

/// The [`ShelfTaste::heading_works`] key of a heading of `kind` (`author`,
/// `narrator`, `genre` or `wish`) named `name`.
#[must_use]
pub fn heading_key(kind: &str, name: &str) -> String {
    let name = match kind {
        "author" | "narrator" => person_key(name),
        _ => name.to_lowercase(),
    };
    format!("{kind}:{name}")
}

/// The key an author or narrator is known by in a taste: the cleaned name
/// the library matches contributors by, so `C.S. Lewis` and `C. S. Lewis`
/// are one person.
#[must_use]
pub(crate) fn person_key(name: &str) -> String {
    let lower = name.to_lowercase();
    let key = bookclerk_resolve::normalize::clean_author(&lower);
    if key.is_empty() {
        lower
    } else {
        key
    }
}

/// The names of `names` (display name and weight) that can head a shelf
/// when at most `shelves` of them do: the heaviest `shelves`, with every
/// name as heavy as the last of those, since a tie may fall either way.
fn heading_names(names: &HashMap<String, (String, f64)>, shelves: usize) -> Vec<&str> {
    let mut sorted: Vec<&(String, f64)> = names.values().collect();
    sorted.sort_by(|a, b| b.1.total_cmp(&a.1));
    let Some(last) = sorted.get(shelves.saturating_sub(1)).or(sorted.last()) else {
        return Vec::new();
    };
    let floor = last.1;
    sorted
        .into_iter()
        .enumerate()
        .take_while(|(at, (_, weight))| *at < shelves || *weight >= floor)
        .map(|(_, (name, _))| name.as_str())
        .collect()
}

impl ShelfTaste {
    /// Keeps [`Self::heading_works`] only for the headings a feed can
    /// show: the authors, narrator, genres and wishes that would head a
    /// shelf.
    pub fn keep_shown_heading_works(&mut self) {
        let mut shown: HashSet<String> = HashSet::new();
        // A heading the last feed showed may stay while it is among the
        // first `HEADING_POOL` names ([`sticky_headings`]), so the works of
        // every name a feed may still show are kept.
        for name in heading_names(&self.authors, HEADING_POOL) {
            shown.insert(heading_key("author", name));
        }
        for name in heading_names(&self.narrators, HEADING_POOL) {
            shown.insert(heading_key("narrator", name));
        }
        for name in heading_names(&self.categories, HEADING_POOL) {
            shown.insert(heading_key("genre", name));
        }
        for title in self.wish_titles.iter().take(HEADING_POOL) {
            shown.insert(heading_key("wish", title));
        }
        self.heading_works.retain(|key, _| shown.contains(key));
    }

    /// The works of the wishes that may head a "Because you wishlisted"
    /// shelf, newest first: those the ranking measures cards against
    /// ([`crate::recommend::Recommendation::wish_fits`]).
    pub(crate) fn wish_works(&self) -> Vec<String> {
        self.wish_titles
            .iter()
            .take(HEADING_POOL)
            .flat_map(|title| self.works_behind(&heading_key("wish", title)))
            .collect()
    }

    /// The works recorded behind the heading `key`; empty when none are.
    fn works_behind(&self, key: &str) -> Vec<String> {
        self.heading_works.get(key).cloned().unwrap_or_default()
    }
}

/// Most items a shelf keeps for its See all page, best first.
pub const SHELF_DEPTH: usize = 200;
/// Cards a Discover row shows before its See all tile.
pub const ROW_LEN: usize = 20;
/// Fewest cards a shelf needs to be shown at all (the wishlist and the two
/// series shelves are shown with fewer).
pub const MIN_ROW_ITEMS: usize = 8;
/// Leading cards of a row that no row above it opens with, so the first
/// screen of the page never shows one title twice. Past them a row may
/// repeat titles other rows hold.
pub const FIRST_SCREEN: usize = 6;
/// How far down the taste's names a heading the last feed showed may slip
/// and still keep its shelf.
const HEADING_POOL: usize = 10;
/// How much heavier a new heading must be than one the last feed showed
/// to take its place: 1.25 means 25% heavier.
const HEADING_MARGIN: f64 = 1.25;
/// Legacy per-shelf cap: [`build_discover_feed`] clamps its `per_shelf` to it.
const SHELF_CAP: usize = 48;
/// How many “more from {Author}” shelves to emit from top taste weights.
const AUTHOR_SHELVES: usize = 3;
/// How many “if you like {Author}” shelves to emit from top taste weights.
const BECAUSE_SHELVES: usize = 2;
/// How many “because you like {Genre}” shelves to emit from top categories.
const GENRE_SHELVES: usize = 3;
/// How many “because you wishlisted {Title}” shelves to emit, newest wish first.
const WISH_SHELVES: usize = 3;
/// Most titles of one series on a shelf that is not about series, so one
/// long series cannot crowd the others out.
pub const SERIES_CAP: usize = 2;
/// Most titles by one author on a shelf that caps authors
/// ([`SeriesRule::CapAuthors`]), so one prolific author a taste leans to
/// cannot be the whole shelf.
pub const AUTHOR_CAP: usize = 2;
/// Most titles by one author among the first places of a "Because you
/// wishlisted" shelf: a few more books by the wish's author belong there,
/// but the shelf is about books like the wish, so the rest go to other
/// authors while there are any.
pub const WISH_AUTHOR_CAP: usize = 3;
/// Most titles a "Because you wishlisted" shelf takes for being near the
/// wish by meaning, beside the stores' related titles.
const WISH_NEAR: usize = ROW_LEN;

/// Shelf kinds Discover can emit (for config / UI ignore lists).
#[must_use]
pub fn shelf_kind_catalog() -> Vec<ShelfKindInfo> {
    vec![
        kind("finish_series", "Finish these series"),
        kind("follows", "From what you follow"),
        kind("keep_listening", "Pick up where you left off"),
        kind("wish", "Because you wishlisted {Title}"),
        kind("author", "More from {Author}"),
        kind("because", "If you like {Author}"),
        kind("narrator", "Narrated by {Narrator}"),
        kind("genre", "Because you like {Genre}"),
        kind("starter_genre", "Popular in {Genre}"),
        kind("similar_taste", "Similar to your books and wishes"),
        kind("feed", "Lists from {Store}"),
        kind("from_store", "Picked for you on {Store}"),
        kind("requests", "On the wishlist"),
        kind("top_picks", "Top picks for you"),
    ]
}

/// Builds one catalog entry for the operator ignore-list UI.
fn kind(id: &str, label: &str) -> ShelfKindInfo {
    ShelfKindInfo {
        id: id.to_string(),
        label: label.to_string(),
    }
}

/// The ignore entries that hide what a person does not want on Discover.
///
/// # Arguments
///
/// * `disabled` - The shelves they turned off.
/// * `excluded_sources` - The stores they leave out of Discover, by
///   storefront id.
///
/// # Returns
///
/// `disabled`, and for each left-out store `feed:<store>`, which
/// [`shelf_is_disabled`] matches to every shelf of that store's feeds.
#[must_use]
pub fn hidden_shelves(mut disabled: Vec<String>, excluded_sources: &[String]) -> Vec<String> {
    disabled.extend(
        excluded_sources
            .iter()
            .map(|source| source.trim())
            .filter(|source| !source.is_empty())
            .map(|source| format!("feed:{source}")),
    );
    disabled
}

/// Whether `shelf_id` matches an ignore entry (exact, kind prefix, or `from_store`).
///
/// # Arguments
///
/// * `shelf_id` - Shelf id to test against the ignore list.
/// * `disabled` - Ignore-list entries from user preferences.
///
/// # Returns
///
/// `true` when the predicate holds.
#[must_use]
pub fn shelf_is_disabled(shelf_id: &str, disabled: &[String]) -> bool {
    if disabled.is_empty() {
        return false;
    }
    let id = shelf_id.to_ascii_lowercase();
    for raw in disabled {
        let d = raw.trim().to_ascii_lowercase();
        if d.is_empty() {
            continue;
        }
        if id == d {
            return true;
        }
        if id.starts_with(&format!("{d}:")) {
            return true;
        }
        // Chirp's deals were one shelf, `chirp_deals`, before stores
        // published feeds; a patron who hid it keeps Chirp's deal feeds
        // hidden.
        if d == "chirp_deals" && (id == "feed:chirp:top-deals" || id == "feed:chirp:free-deals") {
            return true;
        }
        if d == "from_store" && id.starts_with("from_") {
            return true;
        }
        // Allow `from_audible` style entries to match `from_audible` shelves.
        if d.starts_with("from_") && id == d {
            return true;
        }
    }
    false
}

/// One store feed as a Discover shelf: a ranked list a storefront
/// publishes (see `docs/adr/storefront-feeds.md`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeedShelf {
    /// Shelf id, `feed:<storefront id>:<feed id>`.
    pub id: String,
    /// The feed's title.
    pub title: String,
    /// The line under the title: who publishes the list.
    pub subtitle: Option<String>,
    /// Rank on the list (1-based) by store edition, `(source, product
    /// id)`.
    pub ranks: HashMap<(String, String), u32>,
    /// Rank on the list (1-based) by library work (`works.id`), for
    /// entries that are work recommendations: a bestseller list's print
    /// and ebook editions, placed under their works by the edition lookup.
    /// Any card of the work takes the rank.
    pub work_ranks: HashMap<String, u32>,
}

impl FeedShelf {
    /// The shelf id of feed `feed_id` of the storefront whose plugin id is
    /// `source` (`chirp`), as `from_<source>` names its store shelf. Both
    /// parts are slugs, so the id is one a See all request can name.
    #[must_use]
    pub fn shelf_id(source: &str, feed_id: &str) -> String {
        format!("feed:{source}:{feed_id}")
    }

    /// The best rank on this list of any store edition of `r`, or of its
    /// work, if any is on it.
    fn rank_of(&self, r: &Recommendation) -> Option<u32> {
        let by_work = r
            .work_id
            .as_ref()
            .and_then(|work| self.work_ranks.get(work).copied());
        let own = r
            .candidate_source
            .as_deref()
            .zip(r.candidate_product_id.as_deref());
        own.into_iter()
            .chain(
                r.store_editions
                    .iter()
                    .map(|e| (e.source.as_str(), e.product_id.as_str())),
            )
            .filter_map(|(source, product)| {
                self.ranks
                    .get(&(source.to_string(), product.to_string()))
                    .copied()
            })
            .chain(by_work)
            .min()
    }
}

/// How a shelf orders titles of equal key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ties {
    /// They keep the order the recommendations came in.
    Kept,
    /// The highest whole score first; equal on that too, they keep their
    /// order.
    ByScore,
}

/// How a shelf's See all page orders its titles.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum ShelfSort {
    /// The shelf's own order: best for the subject first.
    #[default]
    Best,
    /// Newest publication date first; titles without a date last.
    Newest,
    /// Lowest known price first (the cheapest store on the card); titles
    /// without a price last.
    Price,
    /// Shortest runtime first; titles without a runtime last.
    Shortest,
    /// Longest runtime first; titles without a runtime last.
    Longest,
}

/// Reads a catalog publication date as `(year, month, day)` for ordering.
///
/// Accepts the ISO forms (`2024-01-31`, with or without a time after it,
/// `2024-01` and `2024`) and the storefront forms `01/31/2024` and
/// `31.01.2024`. A missing month or day reads as 0, so a bare year sorts
/// before every dated day of that year.
///
/// # Returns
///
/// The day, or `None` when the string is in none of those forms.
fn publication_day(raw: &str) -> Option<(i32, u32, u32)> {
    use chrono::Datelike;
    let raw = raw.trim();
    let day = |d: chrono::NaiveDate| (d.year(), d.month(), d.day());
    if let Some(iso) = raw.get(..10) {
        if let Ok(d) = chrono::NaiveDate::parse_from_str(iso, "%Y-%m-%d") {
            return Some(day(d));
        }
    }
    for format in ["%m/%d/%Y", "%d.%m.%Y"] {
        if let Ok(d) = chrono::NaiveDate::parse_from_str(raw, format) {
            return Some(day(d));
        }
    }
    let number = |part: &str, len: usize| {
        (part.len() == len && part.bytes().all(|b| b.is_ascii_digit()))
            .then(|| part.parse::<u32>().ok())
            .flatten()
    };
    let mut parts = raw.split('-');
    let year = i32::try_from(number(parts.next()?, 4)?).ok()?;
    match (parts.next(), parts.next()) {
        (None, _) => Some((year, 0, 0)),
        (Some(month), None) => number(month, 2)
            .filter(|m| (1..=12).contains(m))
            .map(|m| (year, m, 0)),
        (Some(_), Some(_)) => None,
    }
}

/// Orders `items` (a shelf, best first) by `sort`. Titles that tie, or
/// that lack what `sort` compares, keep the shelf's order.
pub fn order_shelf(items: &mut [Recommendation], sort: ShelfSort) {
    /// The lowest price any store on the card quotes, in cents.
    fn lowest_price(r: &Recommendation) -> Option<i64> {
        r.purchase_hints
            .iter()
            .filter_map(|h| h.price_cents.or(h.list_price_cents))
            .min()
    }
    match sort {
        ShelfSort::Best => {}
        ShelfSort::Newest => items.sort_by(|a, b| {
            // Missing or unreadable dates sort last.
            let date = |r: &Recommendation| r.published_at.as_deref().and_then(publication_day);
            match (date(a), date(b)) {
                (Some(x), Some(y)) => y.cmp(&x),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            }
        }),
        ShelfSort::Price => items.sort_by_key(|r| (lowest_price(r).is_none(), lowest_price(r))),
        ShelfSort::Shortest => {
            items.sort_by_key(|r| (r.length_minutes.is_none(), r.length_minutes));
        }
        ShelfSort::Longest => items.sort_by_key(|r| {
            (
                r.length_minutes.is_none(),
                std::cmp::Reverse(r.length_minutes),
            )
        }),
    }
}

/// How a shelf treats several titles of one series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SeriesRule {
    /// At most [`SERIES_CAP`] titles per series; the rest wait for another shelf.
    Cap,
    /// [`Self::Cap`], the first row shared out between the interests of the
    /// taste ([`FeedBuilder::varied`]).
    CapInterests,
    /// [`Self::CapInterests`], and at most [`AUTHOR_CAP`] titles by one author, for
    /// a shelf that is about what books are like and not who wrote them.
    CapAuthors,
    /// Every title may stay, but series take turns so the top of the shelf
    /// shows several of them rather than one in a row.
    Interleave,
}

/// How deep shelves go and how much of each row must be fresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShelfLayout {
    /// Most items a shelf keeps, best first.
    pub depth: usize,
    /// Fewest items a shelf needs to be shown; the wishlist and the two
    /// series shelves are shown with fewer.
    pub min_items: usize,
    /// Leading places of each row that no earlier row opens with. A row
    /// with fewer fresh titles than this keeps only those, and holds no
    /// repeats; at `depth` or more no title is ever on two shelves.
    pub first_screen: usize,
}

impl ShelfLayout {
    /// The Discover page's layout: [`SHELF_DEPTH`] deep, at least
    /// [`MIN_ROW_ITEMS`] to show, the first [`FIRST_SCREEN`] fresh.
    pub const DISCOVER: Self = Self {
        depth: SHELF_DEPTH,
        min_items: MIN_ROW_ITEMS,
        first_screen: FIRST_SCREEN,
    };

    /// A layout where every title lands on one shelf of at most `per_shelf`
    /// items (clamped to 4..=48) and any non-empty shelf is shown.
    #[must_use]
    pub fn partitioned(per_shelf: usize) -> Self {
        let depth = per_shelf.clamp(4, SHELF_CAP);
        Self {
            depth,
            min_items: 1,
            first_screen: depth,
        }
    }
}

/// Partitions scored recommendations into Discover shelves, every title on
/// one shelf ([`ShelfLayout::partitioned`]); see [`build_discover_feed_with`].
///
/// # Arguments
///
/// * `recs` - Scored recommendations to partition into shelves.
/// * `taste` - Local taste context used to title personalized shelves.
/// * `per_shelf` - Max items per shelf (clamped).
/// * `disabled_shelves` - Shelf kind ids the operator has ignored.
///
/// # Returns
///
/// `DiscoverFeed` result.
#[must_use]
pub fn build_discover_feed(
    recs: &[Recommendation],
    taste: &ShelfTaste,
    per_shelf: usize,
    disabled_shelves: &[String],
) -> DiscoverFeed {
    build_discover_feed_with(
        recs,
        taste,
        ShelfLayout::partitioned(per_shelf),
        &[],
        disabled_shelves,
        &[],
    )
}

/// Groups scored recommendations into Discover shelves.
///
/// Shelves come in a fixed order: the wishlist, the two series shelves,
/// the subject's wishes, similar taste, authors, narrators, genres, the
/// genres the stores were browsed by, the store feeds (`feeds`), one shelf
/// per store, and deals. Each shelf takes, by its own test, the best
/// titles up to `layout.depth`; the first `layout.first_screen` places of
/// a row skip titles an earlier row opens with, so the top of the page
/// never repeats a title, while further places may. A shelf with fewer
/// than `layout.min_items` titles is left out, except the wishlist and the
/// series shelves. A wished title shows on the wishlist shelf alone.
/// Shelves other than the series shelves and the wishlist keep at most
/// [`SERIES_CAP`] titles of one series; those rotate between series
/// instead. A feed shelf follows its list instead: in rank order, its
/// first places may repeat an earlier row's, it keeps titles earlier
/// shelves took, and no series is capped. Every title not wished appears on the
/// shelf of the store where it costs the subject least (member price on
/// stores they have an account with, list price elsewhere, its own store
/// when no price is known), but for one [`Recommendation::off_taste`],
/// which only a feed shelf and the rows about a series or person the
/// subject has show, or [`Recommendation::passed_over`], which the genre
/// shelves and the similar titles leave out too.
///
/// Headings hold still: the authors, narrator, genres and wishes the last
/// feed showed (`previous`, its shelf ids) keep their shelves while they
/// stay among the taste's first ten names (a wish while it is
/// open), unless a new name is 1.25 times heavier.
///
/// # Arguments
///
/// * `recs` - Scored recommendations to group into shelves.
/// * `taste` - Local taste context used to title personalized shelves.
/// * `layout` - How deep shelves go and how much of each row is fresh.
/// * `previous` - Shelf ids of the feed this one replaces, in page order.
/// * `disabled_shelves` - Shelf kind ids the operator has ignored.
///
/// # Returns
///
/// `DiscoverFeed` result.
#[must_use]
pub fn build_discover_feed_with(
    recs: &[Recommendation],
    taste: &ShelfTaste,
    layout: ShelfLayout,
    previous: &[String],
    disabled_shelves: &[String],
    feeds: &[FeedShelf],
) -> DiscoverFeed {
    let previous: HashSet<&str> = previous.iter().map(String::as_str).collect();
    // Shelf id -> the works its heading is named from.
    let mut seeds: HashMap<String, Vec<String>> = HashMap::new();
    let wished = |r: &Recommendation| has_category(r, "requests") || r.from_request;
    let mut builder = FeedBuilder {
        recs,
        layout,
        disabled: disabled_shelves,
        opened: HashSet::new(),
        wished: recs
            .iter()
            .filter(|r| wished(r))
            .map(recommendation_map_key)
            .collect(),
        shelves: Vec::new(),
    };

    // The wishlist opens the page: what people want comes before what the
    // stores suggest, and a wished title shows there alone. The row is in
    // the viewer's own taste order: the shared wish-count boost orders the
    // Wishlist page's global queue, not this person's Discover. Every wish
    // shows, however many share a series: the series take turns.
    let wishlist = builder.take_wished(wished, taste_only_score);
    builder.push_items(
        "requests",
        "On the wishlist",
        Some("Titles people have wishlisted"),
        wishlist,
    );

    builder.push(
        "finish_series",
        "Finish these series",
        Some("Gaps in series you already own"),
        |r| has_category(r, "finish_series"),
        SeriesRule::Interleave,
    );

    builder.push(
        "follows",
        "From what you follow",
        Some("New books from the series and people you follow"),
        |r| has_category(r, "follows"),
        SeriesRule::Interleave,
    );

    builder.push(
        "keep_listening",
        "Pick up where you left off",
        Some("Series you’re actively listening to"),
        |r| has_category(r, "keep_listening"),
        SeriesRule::Interleave,
    );

    // Titles the stores found from the subject's own wishes: the wishes the
    // last feed showed while they are open, then the newest.
    for wish in sticky_wishes(&taste.wish_titles, &previous) {
        let id = wish_shelf_id(&wish);
        let works = taste.works_behind(&heading_key("wish", &wish));
        if !shelf_is_disabled(&id, disabled_shelves) {
            let items = builder.take_wish(&wish, works.first().map(String::as_str));
            builder.push_items(
                &id,
                &format!("Because you wishlisted {wish}"),
                Some("Related to a title on your wishlist"),
                items,
            );
        }
        seeds.insert(id, works);
    }

    // Discover opens with the shelf that fits the taste best; the CLI's
    // partitioned feed keeps its old order, where the named shelves claim
    // their titles first.
    let partitioned = builder.layout.first_screen >= builder.layout.depth;
    if !partitioned {
        push_similar(&mut builder, disabled_shelves);
    }

    // More from top liked authors.
    for display in sticky_headings(&taste.authors, AUTHOR_SHELVES, "author", &previous) {
        let id = format!("author:{}", slugish(&display.to_lowercase()));
        seeds.insert(
            id.clone(),
            taste.works_behind(&heading_key("author", &display)),
        );
        builder.push(
            &id,
            &format!("More from {display}"),
            Some("Because you’ve liked their work"),
            |r| has_category(r, "author") && names_include(r.authors.as_deref(), &display),
            SeriesRule::Cap,
        );
    }

    // “If you like X, try these” — related/similar hits that are not by X.
    for display in sticky_headings(&taste.authors, BECAUSE_SHELVES, "because", &previous) {
        let id = format!("because:{}", slugish(&display.to_lowercase()));
        seeds.insert(
            id.clone(),
            taste.works_behind(&heading_key("author", &display)),
        );
        builder.push(
            &id,
            &format!("If you like {display}"),
            Some("Related titles and similar tastes — new voices"),
            |r| because_you_like(r, &display, taste),
            SeriesRule::Cap,
        );
    }

    // Narrators you love.
    for display in sticky_headings(&taste.narrators, 1, "narrator", &previous) {
        let id = format!("narrator:{}", slugish(&display.to_lowercase()));
        seeds.insert(
            id.clone(),
            taste.works_behind(&heading_key("narrator", &display)),
        );
        builder.push(
            &id,
            &format!("Narrated by {display}"),
            Some("More from a narrator you enjoy"),
            |r| has_category(r, "narrator") && names_include(r.narrators.as_deref(), &display),
            SeriesRule::Cap,
        );
    }

    // Genre / subject shelves from local taste categories.
    for display in sticky_headings(&taste.categories, GENRE_SHELVES, "genre", &previous) {
        let id = format!("genre:{}", slugish(&display.to_lowercase()));
        seeds.insert(
            id.clone(),
            taste.works_behind(&heading_key("genre", &display)),
        );
        builder.push(
            &id,
            &format!("Because you like {display}"),
            Some("Genre and subject overlap from titles you’ve finished"),
            |r| !r.off_taste && !r.passed_over && category_overlap(r, &display),
            SeriesRule::Cap,
        );
    }

    if partitioned {
        push_similar(&mut builder, disabled_shelves);
    }

    // Genres the stores were browsed by (the genres the taste leans to,
    // and the starter genres while it is thin): one shelf per genre, best
    // title first. A title only the genre speaks for, that fits nothing in
    // the taste, is on none of them.
    for genre in starter_genres(recs) {
        let id = format!("starter_genre:{}", genre_slug(&genre));
        builder.push(
            &id,
            &format!("Popular in {genre}"),
            Some("Popular in the stores, ranked for you"),
            |r| {
                !kept_off(r)
                    && r.starter_genre
                        .as_deref()
                        .is_some_and(|g| g.eq_ignore_ascii_case(&genre))
            },
            SeriesRule::Cap,
        );
    }

    // The stores' ranked lists, each in its own order.
    for feed in feeds {
        builder.push_feed(feed);
    }

    // Every title not kept off goes under the store where it costs the subject least;
    // the stores already in the library come first. With a partitioned
    // layout only what no shelf took is left for them.
    let placed: HashMap<String, String> = recs
        .iter()
        .filter(|r| {
            let key = recommendation_map_key(r);
            !kept_off(r) && !builder.wished.contains(&key) && !builder.fills_up(&key)
        })
        .filter_map(|r| {
            best_store_for(r, &taste.linked_sources).map(|s| (recommendation_map_key(r), s))
        })
        .collect();
    let mut sources: Vec<String> = placed.values().cloned().collect();
    sources.sort();
    sources.dedup();
    sources.sort_by_key(|s| !taste.owned_sources.contains(s));
    // Each store's shelf is ordered as its subtitle says, by how well a
    // title fits the taste by meaning, the fit its radar shows: a title
    // the radar finds little overlap with does not lead it on points from
    // a genre label or a popular list. Its first row is shared out between
    // the interests of the taste by how much of it each is. Titles of equal fit (none, for a
    // taste with no profile yet) keep the order they were ranked in,
    // highest whole score first.
    for source in sources {
        let display = store_display_name(&source);
        let id = format!("from_{source}");
        if shelf_is_disabled(&id, disabled_shelves) {
            continue;
        }
        let items = builder.take_by(
            |r| placed.get(&recommendation_map_key(r)) == Some(&source),
            SeriesRule::CapInterests,
            |r| r.taste_points,
            Ties::ByScore,
        );
        builder.push_items(
            &id,
            &format!("Picked for you on {display}"),
            Some("Ranked by your taste, shown where it costs least"),
            items,
        );
    }

    let FeedBuilder { mut shelves, .. } = builder;
    for shelf in &mut shelves {
        if let Some(works) = seeds.get(&shelf.id) {
            shelf.seeds.clone_from(works);
        }
    }
    // Keep at least a "Top picks" dump if everything is empty but recs exist.
    // Wished titles stay off it: they belong to the wishlist shelf alone,
    // even when that shelf is hidden. Off-taste titles are no picks either.
    // It is the one row a small new library may have, so it skips the
    // layout's minimum: a short row beats an empty page.
    let mut top: Vec<Recommendation> = if shelves.is_empty() {
        recs.iter()
            .filter(|r| !wished(r) && !kept_off(r))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    if !top.is_empty() && !shelf_is_disabled("top_picks", disabled_shelves) {
        top.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        top.truncate(layout.depth);
        shelves.push(DiscoverShelf {
            id: String::from("top_picks"),
            title: String::from("Top picks for you"),
            subtitle: Some(String::from("Best overall matches right now")),
            total: top.len(),
            items: top,
            seeds: Vec::new(),
        });
    }

    DiscoverFeed {
        shelves,
        shelf_kinds: shelf_kind_catalog(),
        state: None,
        computed_at: None,
        visibility: None,
    }
}

/// Whether a card stays off the shelves that suggest at large: the genres
/// the stores were browsed by, the store shelves and the Top picks.
fn kept_off(r: &Recommendation) -> bool {
    r.off_taste || r.passed_over
}

/// Adds the "Similar to your books and wishes" shelf, unless it is hidden.
///
/// Ordered by how well a title fits the taste by meaning, not by its
/// whole score: a liked author or narrator adds more points than a fit
/// does, and would fill this shelf with that one person's books. A taste
/// built on one author's books fits that author's other books best, so
/// the shelf also takes no more than [`AUTHOR_CAP`] by one author; "More
/// from {Author}" is the shelf for those. Titles of equal fit keep the
/// order they were given in.
fn push_similar(builder: &mut FeedBuilder<'_>, disabled_shelves: &[String]) {
    if shelf_is_disabled("similar_taste", disabled_shelves) {
        return;
    }
    let items = builder.take_by(
        |r| !r.passed_over && has_category(r, "similar_taste"),
        SeriesRule::CapAuthors,
        |r| r.taste_points,
        Ties::Kept,
    );
    builder.push_items(
        "similar_taste",
        "Similar to your books and wishes",
        Some("Matched by what the books are about"),
        items,
    );
}

/// Gives the first [`FIRST_SCREEN`] places of each shelf of `feed` back to
/// titles no earlier shelf opens with, after cards were dropped from the
/// stored shelves (a patron's scope).
///
/// Follows the rule the ranking applied: the wishlist and the store feed
/// shelves (`feed:…`, in their list's rank order) keep their order,
/// another shelf opens with its fresh titles and keeps the rest after
/// them, or keeps only its fresh titles when it has fewer than a first
/// screen of them. Shelves left empty are dropped.
///
/// # Arguments
///
/// * `feed` - A filtered stored feed, shelves in page order.
pub fn reopen_first_screens(feed: &mut DiscoverFeed) {
    let mut opened: HashSet<String> = HashSet::new();
    for shelf in &mut feed.shelves {
        if shelf.id != "requests" && !shelf.id.starts_with("feed:") {
            let mut front = Vec::with_capacity(FIRST_SCREEN);
            let mut rest = Vec::new();
            for r in std::mem::take(&mut shelf.items) {
                if front.len() < FIRST_SCREEN && !opened.contains(&recommendation_map_key(&r)) {
                    front.push(r);
                } else {
                    rest.push(r);
                }
            }
            if front.len() == FIRST_SCREEN {
                front.extend(rest);
            }
            shelf.items = front;
        }
        opened.extend(
            shelf
                .items
                .iter()
                .take(FIRST_SCREEN)
                .map(recommendation_map_key),
        );
    }
    feed.shelves.retain(|shelf| !shelf.items.is_empty());
}

/// The id of the "Because you wishlisted {wish}" shelf.
fn wish_shelf_id(wish: &str) -> String {
    format!("wish:{}", slugish(&wish.to_lowercase()))
}

/// The wishes that head "Because you wishlisted" shelves, at most
/// [`WISH_SHELVES`]: those of `previous` still among the newest
/// [`HEADING_POOL`] wishes, in the order the subject made them, then the
/// newest of the rest.
///
/// # Arguments
///
/// * `wishes` - The subject's open wish titles, newest first: the ones
///   the stores were asked about, so at most the ranking's wish seed
///   limit, since only those bring titles for a wish's shelf.
/// * `previous` - Shelf ids of the feed this one replaces.
fn sticky_wishes(wishes: &[String], previous: &HashSet<&str>) -> Vec<String> {
    let pool: Vec<&String> = wishes.iter().take(HEADING_POOL).collect();
    let mut picked: Vec<&String> = pool
        .iter()
        .copied()
        .filter(|w| previous.contains(wish_shelf_id(w).as_str()))
        .take(WISH_SHELVES)
        .collect();
    for wish in &pool {
        if picked.len() >= WISH_SHELVES {
            break;
        }
        if !picked.contains(wish) {
            picked.push(wish);
        }
    }
    // Newest first, as before, so the rows keep their order on the page.
    picked.sort_by_key(|w| pool.iter().position(|p| p == w));
    picked.into_iter().cloned().collect()
}

/// The display names that head `shelves` shelves of `kind` (`author`,
/// `because`, `narrator` or `genre`), heaviest first.
///
/// A name the last feed showed (its shelf id is in `previous`) keeps its
/// shelf while it is among the first [`HEADING_POOL`] names, unless the
/// name that would take its place is [`HEADING_MARGIN`] times heavier.
///
/// # Arguments
///
/// * `names` - Lowercase name -> (display name, weight).
/// * `shelves` - How many shelves of this kind a feed shows.
/// * `kind` - The shelf id's prefix.
/// * `previous` - Shelf ids of the feed this one replaces.
fn sticky_headings(
    names: &HashMap<String, (String, f64)>,
    shelves: usize,
    kind: &str,
    previous: &HashSet<&str>,
) -> Vec<String> {
    let mut ranked: Vec<&(String, f64)> = names.values().collect();
    // Heaviest first; equal weights by name so the order is the same each run.
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(HEADING_POOL);
    let was_shown = |name: &str| {
        previous.contains(format!("{kind}:{}", slugish(&name.to_lowercase())).as_str())
    };
    let mut picked: Vec<&(String, f64)> = ranked.iter().copied().take(shelves).collect();
    let held: Vec<&(String, f64)> = ranked
        .iter()
        .copied()
        .skip(shelves)
        .filter(|(name, _)| was_shown(name))
        .collect();
    for keep in held {
        // The lightest pick the last feed did not show gives way, when it
        // is not clearly heavier than the heading it would replace.
        let Some(at) = picked
            .iter()
            .enumerate()
            .rev()
            .find(|(_, (name, _))| !was_shown(name))
            .map(|(at, _)| at)
        else {
            break;
        };
        if picked[at].1 < keep.1 * HEADING_MARGIN {
            picked[at] = keep;
        }
    }
    picked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    picked.into_iter().map(|(name, _)| name.clone()).collect()
}

/// Builds the shelves of one feed.
struct FeedBuilder<'a> {
    /// Every scored recommendation.
    recs: &'a [Recommendation],
    /// How deep shelves go and how much of each row is fresh.
    layout: ShelfLayout,
    /// Shelf ids the subject hides.
    disabled: &'a [String],
    /// Map keys of the titles in the first `layout.first_screen` places of
    /// a shelf already built.
    opened: HashSet<String>,
    /// Map keys of the wished titles, which show on the wishlist alone.
    wished: HashSet<String>,
    /// The shelves built so far, in page order.
    shelves: Vec<DiscoverShelf>,
}

/// A recommendation's score without the shared wish-count boost: how well
/// it fits this person's taste alone.
fn taste_only_score(r: &Recommendation) -> f64 {
    // The boost is `wish_count × WISH_COUNT_WEIGHT`, added on top of the
    // taste score (see `combine_wishlist_score`).
    let wishes = u32::try_from(r.wish_count.max(0)).unwrap_or(u32::MAX);
    r.score - f64::from(wishes) * crate::recommend::WISH_COUNT_WEIGHT
}

/// Shelves shown with fewer than [`ShelfLayout::min_items`] titles: the
/// wishlist and the series shelves, whose few titles are the point.
const SHORT_SHELVES: [&str; 3] = ["requests", "finish_series", "keep_listening"];

impl<'a> FeedBuilder<'a> {
    /// Whether the title `key` may no longer go anywhere: with a
    /// partitioned layout every place of a row must be fresh, so a title
    /// one shelf took fills no other.
    fn fills_up(&self, key: &str) -> bool {
        self.layout.first_screen >= self.layout.depth && self.opened.contains(key)
    }

    /// The titles that satisfy `pred`, best first by `key`, de-duplicated
    /// by product key; `ties` says how titles of equal key are ordered.
    fn sorted(
        &self,
        pred: impl Fn(&Recommendation) -> bool,
        key: &impl Fn(&Recommendation) -> f64,
        ties: Ties,
    ) -> Vec<&'a Recommendation> {
        let recs: &'a [Recommendation] = self.recs;
        let mut sorted: Vec<&'a Recommendation> = recs.iter().filter(|r| pred(r)).collect();
        match ties {
            Ties::Kept => {}
            Ties::ByScore => sorted.sort_by(|a, b| {
                b.score
                    .partial_cmp(&a.score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            }),
        }
        sorted.sort_by(|a, b| {
            key(b)
                .partial_cmp(&key(a))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        // De-dupe by product key before any series rule, so a merged
        // duplicate does not use up a series' places.
        let mut seen = HashSet::new();
        sorted.retain(|r| seen.insert(recommendation_map_key(r)));
        sorted
    }

    /// The best titles that satisfy `pred` and are not wished, at most
    /// `layout.depth`, the first `layout.first_screen` of them fresh.
    fn take(
        &mut self,
        pred: impl Fn(&Recommendation) -> bool,
        rule: SeriesRule,
    ) -> Vec<Recommendation> {
        self.take_by(pred, rule, |r| r.score, Ties::Kept)
    }

    /// How many titles at the head of a shelf [`Self::varied`] spreads across
    /// taste axes: the row Discover shows first, or the whole shelf for the
    /// partitioned (CLI) layout, which has no rows.
    fn variety_window(&self) -> usize {
        if self.layout.first_screen >= self.layout.depth {
            self.layout.depth
        } else {
            self.layout.depth.min(ROW_LEN)
        }
    }

    /// `sorted` (best first by `key`) with the places of its first row
    /// ([`Self::variety_window`]) shared out between the interests of the
    /// taste, each getting about as many as it is of the taste, among
    /// titles that fit nearly as well
    /// ([`crate::taste_profile::varied_order`]). Titles that fit no
    /// interest keep their places. The first screen is given to titles no
    /// earlier row opens with, as [`Self::fresh_first`] would, so that
    /// those count for their interests too.
    fn varied(
        &self,
        sorted: Vec<Recommendation>,
        key: &impl Fn(&Recommendation) -> f64,
    ) -> Vec<Recommendation> {
        let ranked: Vec<(f32, Option<crate::taste_profile::RowInterest>)> = sorted
            .iter()
            .map(|r| {
                // Points of a ranking are small numbers: nothing is lost.
                #[allow(clippy::cast_possible_truncation)]
                let score = key(r) as f32;
                (score, r.taste_interest)
            })
            .collect();
        let fresh: Vec<bool> = sorted
            .iter()
            .map(|r| !self.opened.contains(&recommendation_map_key(r)))
            .collect();
        let order = crate::taste_profile::varied_order(
            &ranked,
            self.variety_window(),
            self.layout.first_screen,
            |at| fresh[at],
        );
        let mut titles: Vec<Option<Recommendation>> = sorted.into_iter().map(Some).collect();
        order
            .into_iter()
            .filter_map(|at| titles.get_mut(at)?.take())
            .collect()
    }

    /// [`Self::take`], ordering the titles by `key` (highest first) instead
    /// of their score; `ties` says how titles of equal key are ordered.
    fn take_by(
        &mut self,
        pred: impl Fn(&Recommendation) -> bool,
        rule: SeriesRule,
        key: impl Fn(&Recommendation) -> f64,
        ties: Ties,
    ) -> Vec<Recommendation> {
        let sorted = self.sorted(
            |r| {
                let k = recommendation_map_key(r);
                pred(r) && !self.wished.contains(&k) && !self.fills_up(&k)
            },
            &key,
            ties,
        );
        let all = sorted.len();
        let ordered = match rule {
            SeriesRule::Cap => cap_series(&sorted, all, None),
            // Capped first: a title the cap takes away would count for its
            // interest's part of the row and leave the place to another.
            SeriesRule::CapInterests => self.varied(cap_series(&sorted, all, None), &key),
            SeriesRule::CapAuthors => self.varied(cap_series(&sorted, all, Some(AUTHOR_CAP)), &key),
            SeriesRule::Interleave => interleave_series(&sorted, all),
        };
        self.fresh_first(ordered)
    }

    /// The titles of the "Because you wishlisted `wish`" shelf, `work`
    /// being the wish's work when known.
    ///
    /// Two lists, one after the other: the titles the stores related to
    /// the wish (their expansion of it, nearest the wish first, then best
    /// score), then the [`WISH_NEAR`] titles nearest the wish's work by
    /// meaning ([`Recommendation::wish_fits`]) that are nearer than the
    /// middle title is. A store's related titles are often mostly more by
    /// the same author; the near ones fill the shelf when the stores found
    /// little else. In that order no author has more than [`WISH_AUTHOR_CAP`] titles and no
    /// series more than [`SERIES_CAP`] while other titles are left; the
    /// titles held back for that follow them, so a wish the stores and the
    /// vectors know only its author's books for still has its shelf.
    fn take_wish(&mut self, wish: &str, work: Option<&str>) -> Vec<Recommendation> {
        let open = |r: &Recommendation| {
            let k = recommendation_map_key(r);
            !r.from_request
                && !self.wished.contains(&k)
                && !self.fills_up(&k)
                && (work.is_none() || r.work_id.as_deref() != work)
        };
        let closeness = |r: &Recommendation| {
            work.and_then(|work| {
                r.wish_fits
                    .iter()
                    .find(|(w, _)| w == work)
                    .map(|(_, cosine)| f64::from(*cosine))
            })
        };
        let related = self.sorted(
            |r| open(r) && seeded_by_wish(r, wish),
            &|r| closeness(r).unwrap_or(f64::MIN),
            Ties::ByScore,
        );
        let measured = self.sorted(
            |r| open(r) && closeness(r).is_some(),
            &|r| closeness(r).unwrap_or(f64::MIN),
            Ties::ByScore,
        );
        // Nearer than the middle title of every title measured: a pool
        // with little like the wish lends the shelf little.
        let middle = measured.get(measured.len() / 2).and_then(|r| closeness(r));
        let near: Vec<&Recommendation> = measured
            .iter()
            .copied()
            .take_while(|r| closeness(r) > middle)
            .take(WISH_NEAR)
            .collect();
        // The wish's own related titles first: the stores found them from
        // the wish itself. Titles near it by meaning follow; in a pool
        // gathered for the whole taste the nearest are often only of the
        // same broad kind. A related title no nearer than the middle (a
        // store's broad genre list reaches far) waits until after them.
        let (close, far): (Vec<&Recommendation>, Vec<&Recommendation>) = related
            .iter()
            .copied()
            .partition(|r| middle.is_none() || closeness(r).is_none() || closeness(r) >= middle);
        let mut turns: Vec<&Recommendation> = Vec::with_capacity(related.len() + near.len());
        let mut seen: HashSet<String> = HashSet::new();
        for r in close.iter().chain(&near).chain(&far) {
            if seen.insert(recommendation_map_key(r)) {
                turns.push(r);
            }
        }
        let kept = cap_series_authors(&turns, WISH_AUTHOR_CAP);
        let kept_keys: HashSet<String> = kept.iter().map(recommendation_map_key).collect();
        let mut ordered = kept;
        ordered.extend(
            turns
                .into_iter()
                .filter(|r| !kept_keys.contains(&recommendation_map_key(r)))
                .cloned(),
        );
        self.fresh_first(ordered)
    }

    /// The wished titles that satisfy `pred`, ordered by `key`, series
    /// taking turns, at most `layout.depth`. Wishes past that show on no
    /// shelf: every wish stays off the other shelves.
    fn take_wished(
        &mut self,
        pred: impl Fn(&Recommendation) -> bool,
        key: impl Fn(&Recommendation) -> f64,
    ) -> Vec<Recommendation> {
        let sorted = self.sorted(pred, &key, Ties::Kept);
        let mut wished = interleave_series(&sorted, sorted.len());
        wished.truncate(self.layout.depth);
        wished
    }

    /// `ordered` with its first `layout.first_screen` places given to
    /// titles no earlier row opens with, the others following in order, at
    /// most `layout.depth` in all. With fewer fresh titles than that, only
    /// the fresh ones: a repeat never opens a row.
    fn fresh_first(&self, ordered: Vec<Recommendation>) -> Vec<Recommendation> {
        let screen = self.layout.first_screen.min(self.layout.depth);
        let mut front = Vec::with_capacity(screen);
        let mut rest = Vec::new();
        for r in ordered {
            if front.len() < screen && !self.opened.contains(&recommendation_map_key(&r)) {
                front.push(r);
            } else {
                rest.push(r);
            }
        }
        if front.len() < screen {
            return front;
        }
        front.extend(rest);
        front.truncate(self.layout.depth);
        front
    }

    /// Adds the shelf of a store feed, unless it is hidden: the titles on
    /// the list in its own rank order, at most `layout.depth`. Its first
    /// places are not given to fresh titles, titles earlier shelves took
    /// stay (in a partitioned layout too) and no series is capped, so the
    /// shelf reads as the list does; wished titles still show on the
    /// wishlist alone.
    fn push_feed(&mut self, feed: &FeedShelf) {
        if shelf_is_disabled(&feed.id, self.disabled) {
            return;
        }
        let recs: &'a [Recommendation] = self.recs;
        let mut ranked: Vec<(u32, &Recommendation)> = recs
            .iter()
            .filter(|r| {
                let key = recommendation_map_key(r);
                // Not `fills_up`: a feed keeps titles earlier shelves took,
                // in the partitioned layout too.
                !self.wished.contains(&key)
            })
            .filter_map(|r| feed.rank_of(r).map(|rank| (rank, r)))
            .collect();
        ranked.sort_by_key(|(rank, _)| *rank);
        let mut seen = HashSet::new();
        let items: Vec<Recommendation> = ranked
            .into_iter()
            .filter(|(_, r)| seen.insert(recommendation_map_key(r)))
            .take(self.layout.depth)
            .map(|(_, r)| r.clone())
            .collect();
        self.push_items(&feed.id, &feed.title, feed.subtitle.as_deref(), items);
    }

    /// Adds the shelf of the best titles that satisfy `pred`, unless it is
    /// hidden or too short.
    fn push(
        &mut self,
        id: &str,
        title: &str,
        subtitle: Option<&str>,
        pred: impl Fn(&Recommendation) -> bool,
        rule: SeriesRule,
    ) {
        if shelf_is_disabled(id, self.disabled) {
            return;
        }
        let items = self.take(pred, rule);
        self.push_items(id, title, subtitle, items);
    }

    /// Adds a shelf of titles already chosen, unless it is hidden, empty,
    /// or shorter than `layout.min_items` (the wishlist and the series
    /// shelves need only one), and marks the titles it opens with.
    fn push_items(
        &mut self,
        id: &str,
        title: &str,
        subtitle: Option<&str>,
        items: Vec<Recommendation>,
    ) {
        let needed = if SHORT_SHELVES.contains(&id) {
            1
        } else {
            self.layout.min_items.max(1)
        };
        if items.len() < needed || shelf_is_disabled(id, self.disabled) {
            return;
        }
        let screen = self.layout.first_screen.min(self.layout.depth);
        self.opened
            .extend(items.iter().take(screen).map(recommendation_map_key));
        self.shelves.push(DiscoverShelf {
            id: id.to_string(),
            title: title.to_string(),
            subtitle: subtitle.map(str::to_string),
            total: items.len(),
            items,
            seeds: Vec::new(),
        });
    }
}

/// The series a title belongs to, as a comparison key, when it names one.
fn series_key(r: &Recommendation) -> Option<String> {
    r.series
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
}

/// Every title of `sorted` (best first) that [`cap_series`] keeps with at
/// most `author_cap` titles by one author.
fn cap_series_authors(sorted: &[&Recommendation], author_cap: usize) -> Vec<Recommendation> {
    cap_series(sorted, sorted.len(), Some(author_cap))
}

/// The first `cap` of `sorted` (best first) with at most [`SERIES_CAP`]
/// titles of one series; titles without a series are not limited. With
/// `author_cap`, also at most that many titles by one author: a title
/// counts for each author it names, and is left out when any of them has
/// had their share.
fn cap_series(
    sorted: &[&Recommendation],
    cap: usize,
    author_cap: Option<usize>,
) -> Vec<Recommendation> {
    let mut per_series: HashMap<String, usize> = HashMap::new();
    let mut per_author: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::with_capacity(cap.min(sorted.len()));
    for r in sorted {
        if out.len() >= cap {
            break;
        }
        let authors: Vec<String> = r
            .authors
            .as_deref()
            .map(split_people)
            .unwrap_or_default()
            .into_iter()
            .map(|name| person_key(&name))
            .collect();
        if let Some(author_cap) = author_cap {
            if authors
                .iter()
                .any(|name| per_author.get(name).copied().unwrap_or(0) >= author_cap)
            {
                continue;
            }
        }
        if let Some(series) = series_key(r) {
            let n = per_series.entry(series).or_insert(0);
            if *n >= SERIES_CAP {
                continue;
            }
            *n += 1;
        }
        for name in authors {
            *per_author.entry(name).or_insert(0) += 1;
        }
        out.push((*r).clone());
    }
    out
}

/// Up to `cap` of `sorted` (best first), taking one title from each series
/// in turn so the shelf opens with several series rather than one.
///
/// Series are ordered by their best title; a title without a series is a
/// group of its own.
fn interleave_series(sorted: &[&Recommendation], cap: usize) -> Vec<Recommendation> {
    let mut groups: Vec<std::collections::VecDeque<&Recommendation>> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for r in sorted {
        match series_key(r) {
            Some(series) => {
                let at = *index.entry(series).or_insert_with(|| {
                    groups.push(std::collections::VecDeque::new());
                    groups.len() - 1
                });
                groups[at].push_back(*r);
            }
            None => groups.push(std::collections::VecDeque::from([*r])),
        }
    }
    let mut out = Vec::with_capacity(cap.min(sorted.len()));
    while out.len() < cap {
        let mut took = false;
        for group in &mut groups {
            if out.len() >= cap {
                break;
            }
            if let Some(r) = group.pop_front() {
                out.push(r.clone());
                took = true;
            }
        }
        if !took {
            break;
        }
    }
    out
}

/// True when the stores found `r` by expanding the wish `wish_title`, and
/// `r` is not that wished title itself.
fn seeded_by_wish(r: &Recommendation, wish_title: &str) -> bool {
    !r.from_request
        && r.seed_title
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case(wish_title))
        && !crate::identity::works_match(&r.title, None, wish_title, None)
}

/// The starter genres among `recs`, in the order they first appear by score.
fn starter_genres(recs: &[Recommendation]) -> Vec<String> {
    let mut sorted: Vec<&Recommendation> =
        recs.iter().filter(|r| r.starter_genre.is_some()).collect();
    sorted.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut out: Vec<String> = Vec::new();
    for r in sorted {
        if let Some(genre) = r.starter_genre.as_deref() {
            if !out.iter().any(|g| g.eq_ignore_ascii_case(genre)) {
                out.push(genre.to_string());
            }
        }
    }
    out
}

/// The store whose shelf shows `r`: the priced edition that costs the
/// subject least (member price on `linked` stores, list price elsewhere),
/// else the store the card came from.
fn best_store_for(r: &Recommendation, linked: &HashSet<String>) -> Option<String> {
    let cheapest = r
        .purchase_hints
        .iter()
        .filter_map(|hint| {
            let source = hint.source.trim().to_ascii_lowercase();
            if source.is_empty() {
                return None;
            }
            let as_member = linked.contains(&source);
            crate::purchase::effective_price_cents(hint, as_member).map(|cents| (cents, source))
        })
        .min_by_key(|(cents, _)| *cents)
        .map(|(_, source)| source);
    cheapest.or_else(|| {
        r.candidate_source
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
    })
}

/// True when `names` (a delimited list of people) includes `name`.
pub(crate) fn names_include(names: Option<&str>, name: &str) -> bool {
    let name = person_key(name);
    names
        .map(|list| split_people(list).iter().any(|n| person_key(n) == name))
        .unwrap_or(false)
}

/// True when the recommendation lists `kind` among its categories (case-insensitive).
fn has_category(r: &Recommendation, kind: &str) -> bool {
    r.categories.iter().any(|c| c.eq_ignore_ascii_case(kind))
}

/// True when a genre-tagged rec shares a seed category with the liked genre.
fn category_overlap(r: &Recommendation, liked_category: &str) -> bool {
    if !has_category(r, "genre") {
        return false;
    }
    let want = liked_category.to_ascii_lowercase();
    r.seed_categories
        .as_deref()
        .map(|cats| {
            bookclerk_library::genre_labels(cats).any(|c| {
                c.eq_ignore_ascii_case(liked_category) || c.to_ascii_lowercase().contains(&want)
            })
        })
        .unwrap_or(false)
}

/// Operator-facing storefront name (`audible` → `Audible`); unknown ids are title-cased.
#[must_use]
pub fn store_display_name(source: &str) -> String {
    match source {
        "audible" => String::from("Audible"),
        "libro" => String::from("Libro.fm"),
        "chirp" => String::from("Chirp"),
        "graphicaudio" => String::from("GraphicAudio"),
        "librivox" => String::from("LibriVox"),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(c) => format!("{}{}", c.to_ascii_uppercase(), chars.as_str()),
                None => other.to_string(),
            }
        }
    }
}

/// True when a rec is related/similar to a liked author but not by that author.
fn because_you_like(r: &Recommendation, liked_author: &str, taste: &ShelfTaste) -> bool {
    // An off-taste title (a children's book, for a reader of none) is not
    // what a liked author's readers are shown next.
    if r.from_request || r.off_taste || has_category(r, "author") {
        return false;
    }
    // Prefer structured tags when present; fall back to origin/reason parsing.
    if !(has_category(r, "because")
        || has_category(r, "similar_taste")
        || r.reasons
            .iter()
            .any(|x| x.contains("related") || x.contains(crate::recommend::SIMILAR_REASON)))
    {
        return false;
    }
    // Must not be another book by the same liked author.
    if names_include(r.authors.as_deref(), liked_author) {
        return false;
    }

    let liked = liked_author.to_lowercase();
    let liked_key = person_key(liked_author);
    // Seeded from a title by that author (related / series expand).
    let from_their_seed = r.reasons.iter().any(|origin_line| {
        // origins look like `libro related to “Title”` — match seed title map.
        for (seed_title, authors) in &taste.seed_authors_by_title {
            if !authors.iter().any(|a| person_key(a) == liked_key) {
                continue;
            }
            if origin_line.to_lowercase().contains(seed_title) {
                return true;
            }
        }
        false
    });
    if from_their_seed {
        return true;
    }

    // Strong similarity / storefront related without being the same author.
    let similar = r
        .reasons
        .iter()
        .any(|x| x.contains(crate::recommend::SIMILAR_REASON) || x.contains("related"));
    if similar {
        // Prefer when overall taste includes this author heavily — already gated by shelf.
        return !liked.is_empty();
    }
    false
}

/// Splits a contributor/category string on `,`, `;`, `&`, and `/`.
fn split_people(s: &str) -> Vec<String> {
    s.split([',', ';', '&', '/'])
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

/// The slug of a genre in a shelf id. A label written only in ASCII keeps
/// its [`slugish`] slug. [`slugish`] drops every other letter, so two
/// labels in another script would share one id (and hiding one shelf
/// would hide both): such a label also carries the first eight hex digits
/// of the hash of its lowercase form.
fn genre_slug(genre: &str) -> String {
    let lower = genre.to_lowercase();
    let slug = slugish(&lower);
    if lower.chars().any(|c| c.is_alphanumeric() && !c.is_ascii()) {
        let hash = crate::embed::text_hash(&lower);
        let short = hash.get(..8).unwrap_or(&hash);
        if slug.is_empty() {
            short.to_string()
        } else {
            format!("{slug}-{short}")
        }
    } else {
        slug
    }
}

/// Longest slug in a shelf id, in bytes, so every id the builder makes
/// stays within [`crate::shelf_request::SHELF_ID_MAX_BYTES`] and See all
/// can open it. The longest prefix (`starter_genre:`) plus a genre slug's
/// hash suffix still leaves room.
const SLUG_MAX_BYTES: usize = 120;

/// Lowercase ASCII slug used in shelf ids (`More from Jane Doe` → `jane-doe`).
///
/// A slug longer than [`SLUG_MAX_BYTES`] is cut and ends with `-` and the
/// first eight hex digits of the hash of `s`, so two long names that share
/// a start still get two ids.
fn slugish(s: &str) -> String {
    let out = slug_letters(s);
    if out.len() <= SLUG_MAX_BYTES {
        return out;
    }
    let hash = crate::embed::text_hash(s);
    let short = hash.get(..8).unwrap_or(&hash);
    // The slug is ASCII, so any byte offset is a char boundary.
    let mut cut = out[..SLUG_MAX_BYTES - short.len() - 1].to_string();
    while cut.ends_with('-') {
        cut.pop();
    }
    format!("{cut}-{short}")
}

/// [`slugish`] before the length cap: ASCII letters and digits, lowercase,
/// with one `-` for each run of anything else.
fn slug_letters(s: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

/// Flatten shelves into a unique score-sorted list (CLI / legacy).
///
/// # Arguments
///
/// * `feed` - Discover feed to flatten.
/// * `limit` - Maximum number of results to return.
///
/// # Returns
///
/// Collected results (may be empty).
#[must_use]
pub fn flatten_feed(feed: &DiscoverFeed, limit: usize) -> Vec<Recommendation> {
    let mut by_key: HashMap<String, Recommendation> = HashMap::new();
    for shelf in &feed.shelves {
        for r in &shelf.items {
            let key = recommendation_map_key(r);
            by_key
                .entry(key)
                .and_modify(|e| {
                    if r.score > e.score {
                        *e = r.clone();
                    }
                })
                .or_insert_with(|| r.clone());
        }
    }
    let mut out: Vec<_> = by_key.into_values().collect();
    out.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out.truncate(limit);
    out
}

/// Fewest items a shelf keeps while [`fit_feed_within`] shrinks a feed.
const FIT_MIN_ITEMS: usize = 4;

/// Characters of a description kept once [`fit_feed_within`] finds a feed
/// too large. A card shows a few lines at most, and the title dialog asks
/// for the whole blurb when the stored one is short or ends in `…`.
const FIT_DESCRIPTION_CHARS: usize = 300;

/// Reasons a card keeps once [`fit_feed_within`] finds a feed too large.
/// The page shows the first one it does not already show as a badge.
const FIT_REASONS: usize = 3;

/// Encodes `feed` with `encode` so it stays within `budget` bytes once
/// stored, shrinking it first.
///
/// The database plugins count a row as JSON, where the feed is itself a
/// JSON string, so every quote and backslash in it takes two bytes and a
/// control character six. The budget is checked against that escaped form, which is never
/// shorter than the feed itself.
///
/// What the page shows least goes first, so rows keep their cards: every
/// shelf's See all depth is cut, a round at a time, to three quarters of
/// the deepest shelf, down to [`ROW_LEN`]. Then each card keeps
/// [`FIT_REASONS`] reasons and loses `seed_categories`, then descriptions
/// left on cards are shortened to [`FIT_DESCRIPTION_CHARS`] (the title
/// dialog reads the whole blurb when the stored one ends in `…`). Only
/// then is every shelf cut further, down to [`FIT_MIN_ITEMS`], and last
/// shelves are dropped from the end. The top of each shelf is kept, since
/// shelves are sorted best first.
///
/// # Arguments
///
/// * `feed` - Feed to encode; trimmed in place when it is too large.
/// * `budget` - Most bytes the encoded feed may take as an escaped JSON
///   string.
/// * `encode` - Encodes the feed in its stored form.
///
/// # Returns
///
/// The encoded feed (unescaped). An empty feed is returned even when
/// `budget` is smaller than it.
///
/// # Errors
///
/// Returns the error `encode` returns.
pub(crate) fn fit_feed_within(
    feed: &mut DiscoverFeed,
    budget: usize,
    encode: impl Fn(&DiscoverFeed) -> Result<String, serde_json::Error>,
) -> Result<String, serde_json::Error> {
    let mut descriptions_cut = false;
    let mut extras_cut = false;
    loop {
        let json = encode(feed)?;
        if serde_json::to_string(&json)?.len() <= budget {
            return Ok(json);
        }
        let longest = feed
            .shelves
            .iter()
            .map(|s| s.items.len())
            .max()
            .unwrap_or(0);
        if longest > ROW_LEN {
            let cap = (longest * 3 / 4).max(ROW_LEN);
            for shelf in &mut feed.shelves {
                shelf.items.truncate(cap);
                shelf.total = shelf.items.len();
            }
            continue;
        }
        if !extras_cut {
            extras_cut = true;
            for item in feed.shelves.iter_mut().flat_map(|s| s.items.iter_mut()) {
                item.reasons.truncate(FIT_REASONS);
                item.seed_categories = None;
            }
            continue;
        }
        if !descriptions_cut {
            descriptions_cut = true;
            for item in feed.shelves.iter_mut().flat_map(|s| s.items.iter_mut()) {
                if let Some(text) = item.description.as_mut() {
                    if let Some((end, _)) = text.char_indices().nth(FIT_DESCRIPTION_CHARS) {
                        text.truncate(end);
                        text.push('…');
                    }
                }
            }
            continue;
        }
        if longest > FIT_MIN_ITEMS {
            let cap = (longest * 3 / 4).max(FIT_MIN_ITEMS);
            for shelf in &mut feed.shelves {
                shelf.items.truncate(cap);
                shelf.total = shelf.items.len();
            }
            continue;
        }
        if feed.shelves.pop().is_none() {
            return Ok(json);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes `feed` as plain JSON within `budget`, as the stored form
    /// does once pool metadata is left out.
    fn encode_feed_within(
        feed: &mut DiscoverFeed,
        budget: usize,
    ) -> Result<String, serde_json::Error> {
        fit_feed_within(feed, budget, serde_json::to_string)
    }

    fn rec(title: &str, score: f64, categories: &[&str]) -> Recommendation {
        let mut r = Recommendation {
            title: title.into(),
            authors: Some("Ada Author".into()),
            series: Some("Test Series".into()),
            series_index: Some("3".into()),
            asin: Some(title.into()),
            score,
            candidate_source: Some("audible".into()),
            candidate_product_id: Some(title.into()),
            categories: categories.iter().map(|s| (*s).to_string()).collect(),
            ..Default::default()
        };
        r.work_key = recommendation_map_key(&r);
        r
    }

    /// Shelf ids of `feed`, in page order.
    fn ids(feed: &DiscoverFeed) -> Vec<&str> {
        feed.shelves.iter().map(|s| s.id.as_str()).collect()
    }

    /// Titles on the shelf `id` of `feed` (empty when there is no such shelf).
    fn titles<'a>(feed: &'a DiscoverFeed, id: &str) -> Vec<&'a str> {
        feed.shelves
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.items.iter().map(|r| r.title.as_str()).collect())
            .unwrap_or_default()
    }

    /// A taste that likes Ada Author.
    fn ada_taste() -> ShelfTaste {
        let mut taste = ShelfTaste::default();
        taste
            .authors
            .insert("ada author".into(), ("Ada Author".into(), 5.0));
        taste
    }

    #[test]
    fn genres_in_another_script_get_shelf_ids_of_their_own() {
        assert_eq!(genre_slug("Science Fiction"), "science-fiction");
        assert_eq!(genre_slug("Mystery & Thriller"), "mystery-thriller");
        let (scifi, history) = (genre_slug("科幻"), genre_slug("历史"));
        assert_ne!(scifi, history);
        assert_eq!(scifi.len(), 8);
        assert_eq!(scifi, genre_slug("科幻"), "the same label, the same id");
        let mixed = genre_slug("Krimi & Thriller für Kinder");
        assert!(mixed.starts_with("krimi-thriller-f-r-kinder-"), "{mixed}");
        assert_ne!(mixed, genre_slug("Krimi & Thriller for Kinder"));
    }

    #[test]
    fn a_shelf_records_the_works_its_heading_is_named_from() {
        let mut taste = ada_taste();
        taste
            .authors
            .insert("bo pen".into(), ("Bo Pen".into(), 1.0));
        taste.wish_titles = vec!["Dune".into()];
        taste
            .heading_works
            .insert(heading_key("author", "Ada Author"), vec!["w-ada".into()]);
        taste
            .heading_works
            .insert(heading_key("wish", "Dune"), vec!["w-dune".into()]);
        let mut wished = rec("Like Dune", 4.0, &["from_store"]);
        wished.seed_title = Some("Dune".into());
        let recs = vec![rec("By Ada", 9.0, &["author", "from_store"]), wished];
        let feed = build_discover_feed(&recs, &taste, 8, &[]);
        let seeds = |id: &str| {
            feed.shelves
                .iter()
                .find(|shelf| shelf.id == id)
                .map(|shelf| shelf.seeds.clone())
        };
        assert_eq!(seeds("author:ada-author"), Some(vec!["w-ada".into()]));
        assert_eq!(seeds("wish:dune"), Some(vec!["w-dune".into()]));
        assert_eq!(seeds("from_audible"), None);
        // The page never sees them.
        assert!(!serde_json::to_string(&feed).unwrap().contains("w-ada"));

        // Only headings a feed can show keep their works: the top authors
        // (all of them here), the wishes that may head a shelf (the newest,
        // and those the last feed showed while they stay near the top).
        taste.wish_titles = (0..=HEADING_POOL).map(|n| format!("Wish {n}")).collect();
        let last = heading_key("wish", &format!("Wish {HEADING_POOL}"));
        taste
            .heading_works
            .insert(last.clone(), vec!["w-last".into()]);
        taste
            .heading_works
            .insert(heading_key("genre", "Nothing liked"), vec!["w".into()]);
        taste.keep_shown_heading_works();
        assert!(taste
            .heading_works
            .contains_key(&heading_key("author", "Ada Author")));
        assert!(!taste.heading_works.contains_key(&last));
        assert_eq!(taste.heading_works.len(), 1, "{:?}", taste.heading_works);
    }

    #[test]
    fn the_names_that_can_head_a_shelf_include_ties() {
        let names: HashMap<String, (String, f64)> =
            [("a", 3.0), ("b", 2.0), ("c", 2.0), ("d", 1.0)]
                .into_iter()
                .map(|(name, weight)| (name.to_string(), (name.to_string(), weight)))
                .collect();
        let mut two = heading_names(&names, 2);
        two.sort_unstable();
        assert_eq!(two, ["a", "b", "c"]);
        assert_eq!(heading_names(&names, 9).len(), 4);
        assert!(heading_names(&HashMap::new(), 1).is_empty());
    }

    #[test]
    fn every_title_lands_on_one_shelf() {
        let recs = vec![
            rec("By Ada", 9.0, &["author", "from_store"]),
            rec("Only Store", 3.0, &["from_store"]),
        ];
        let feed = build_discover_feed(&recs, &ada_taste(), 8, &[]);
        assert_eq!(ids(&feed), vec!["author:ada-author", "from_audible"]);
        assert_eq!(titles(&feed, "author:ada-author"), vec!["By Ada"]);
        // The author shelf claimed "By Ada", so the store shelf has the rest.
        assert_eq!(titles(&feed, "from_audible"), vec!["Only Store"]);
    }

    #[test]
    fn a_series_fills_at_most_two_places_off_the_series_shelf() {
        let recs: Vec<Recommendation> = (0..5)
            .map(|i| {
                rec(
                    &format!("Dune {i}"),
                    10.0 - f64::from(i),
                    &["author", "from_store"],
                )
            })
            .collect();
        let feed = build_discover_feed(&recs, &ada_taste(), 8, &[]);
        assert_eq!(
            titles(&feed, "author:ada-author"),
            vec!["Dune 0", "Dune 1"],
            "two of the series on the author shelf"
        );
        assert_eq!(
            titles(&feed, "from_audible"),
            vec!["Dune 2", "Dune 3"],
            "the store shelf takes the next two"
        );
    }

    #[test]
    fn the_series_shelf_rotates_between_series() {
        let mut recs: Vec<Recommendation> = (0..3)
            .map(|i| rec(&format!("A{i}"), 10.0 - f64::from(i), &["finish_series"]))
            .collect();
        for i in 0..2 {
            let mut r = rec(&format!("B{i}"), 5.0 - f64::from(i), &["finish_series"]);
            r.series = Some("Other Series".into());
            recs.push(r);
        }
        let feed = build_discover_feed(&recs, &ShelfTaste::default(), 8, &[]);
        assert_eq!(
            titles(&feed, "finish_series"),
            vec!["A0", "B0", "A1", "B1", "A2"]
        );
    }

    #[test]
    fn what_a_subject_follows_has_its_own_shelf() {
        let recs = vec![
            rec("Followed", 4.0, &["follows"]),
            rec("Elsewhere", 9.0, &["from_store"]),
        ];
        let feed = build_discover_feed(&recs, &ShelfTaste::default(), 8, &[]);
        assert_eq!(titles(&feed, "follows"), vec!["Followed"]);
        let hidden = build_discover_feed(&recs, &ShelfTaste::default(), 8, &["follows".into()]);
        assert!(titles(&hidden, "follows").is_empty());
    }

    #[test]
    fn a_store_shelf_is_ranked_by_taste_fit_not_whole_score() {
        let fitting = |title: &str, score: f64, taste_points: f64| Recommendation {
            taste_points,
            series: None,
            ..rec(title, score, &["from_store"])
        };
        let recs = vec![
            // Points from a genre label or a popular list, little fit.
            fitting("Far Off", 9.0, 0.05),
            fitting("Close", 3.0, 2.5),
            fitting("Closer", 2.0, 3.0),
            // No fit either: kept in the order of their whole score.
            fitting("Unplaced A", 1.5, 0.0),
            fitting("Unplaced B", 1.0, 0.0),
        ];
        let feed = build_discover_feed(&recs, &ShelfTaste::default(), 8, &[]);
        assert_eq!(
            titles(&feed, "from_audible"),
            vec!["Closer", "Close", "Far Off", "Unplaced A", "Unplaced B"]
        );
    }

    #[test]
    fn a_wish_names_its_own_shelf_without_the_wished_title() {
        let taste = ShelfTaste {
            wish_titles: vec!["Dune".into()],
            ..ShelfTaste::default()
        };
        let seeded = |title: &str| Recommendation {
            seed_title: Some("Dune".into()),
            ..rec(title, 4.0, &["because", "from_store"])
        };
        let recs = vec![
            seeded("Dune Messiah"),
            seeded("Dune"),
            rec("Unrelated", 6.0, &["from_store"]),
        ];
        let feed = build_discover_feed(&recs, &taste, 8, &[]);
        assert_eq!(ids(&feed), vec!["wish:dune", "from_audible"]);
        assert_eq!(titles(&feed, "wish:dune"), vec!["Dune Messiah"]);
        // The wished title itself and the unrelated card go to the store,
        // highest score first: neither fits the taste.
        assert_eq!(titles(&feed, "from_audible"), vec!["Unrelated", "Dune"]);
    }

    /// A wish's shelf leads with a few of its author's books, then titles
    /// like it by meaning, not with every book its author wrote; the
    /// author's other books follow.
    #[test]
    fn a_wish_shelf_mixes_its_author_with_titles_like_it() {
        let taste = ShelfTaste {
            wish_titles: vec!["Castle".into()],
            heading_works: HashMap::from([(
                heading_key("wish", "Castle"),
                vec!["w-castle".into()],
            )]),
            ..ShelfTaste::default()
        };
        let card = |title: &str, author: &str, score: f64, fit: f32| Recommendation {
            authors: Some(author.into()),
            series: None,
            series_index: None,
            wish_fits: vec![("w-castle".into(), fit)],
            ..rec(title, score, &["from_store"])
        };
        let by_dick = |title: &str, score: f64| Recommendation {
            seed_title: Some("Castle".into()),
            ..card(title, "Philip K. Dick", score, 0.8)
        };
        let mut recs: Vec<Recommendation> = (1..=6)
            .map(|n| by_dick(&format!("Dick {n}"), 10.0 - f64::from(n)))
            .collect();
        for (title, author, fit) in [
            ("Near A", "Ann", 0.95),
            ("Near B", "Bea", 0.9),
            ("Near C", "Cy", 0.85),
            ("Near D", "Dee", 0.82),
            ("Far A", "Eve", 0.1),
            ("Far B", "Fay", 0.1),
            ("Far C", "Gus", 0.1),
            ("Far D", "Hal", 0.1),
        ] {
            recs.push(card(title, author, 1.0, fit));
        }
        // A store's broad genre list: related, but far from the wish.
        recs.push(Recommendation {
            seed_title: Some("Castle".into()),
            ..card("Staycation", "Ivy", 5.0, 0.1)
        });
        let feed = build_discover_feed(&recs, &taste, 20, &[]);
        assert_eq!(
            titles(&feed, "wish:castle"),
            vec![
                "Dick 1",
                "Dick 2",
                "Dick 3",
                "Near A",
                "Near B",
                "Near C",
                "Near D",
                "Staycation",
                "Dick 4",
                "Dick 5",
                "Dick 6"
            ]
        );
        assert_eq!(feed.shelves[0].seeds, vec!["w-castle".to_string()]);
        // The ranking measures cards against the wish's work.
        assert_eq!(taste.wish_works(), vec!["w-castle".to_string()]);
        // A hidden wish shelf takes nothing: its titles stay for the
        // store's shelf.
        let hidden = build_discover_feed(&recs, &taste, 20, &["wish".into()]);
        assert!(titles(&hidden, "wish:castle").is_empty());
        assert!(titles(&hidden, "from_audible").contains(&"Near A"));
    }

    /// With no vectors to tell what is like a wish, its shelf keeps the
    /// stores' related titles, even when they are all by one author.
    #[test]
    fn a_wish_known_only_by_its_author_keeps_its_shelf() {
        let taste = ShelfTaste {
            wish_titles: vec!["Castle".into()],
            ..ShelfTaste::default()
        };
        let recs: Vec<Recommendation> = (1..=5)
            .map(|n| Recommendation {
                seed_title: Some("Castle".into()),
                authors: Some("Philip K. Dick".into()),
                series: None,
                ..rec(&format!("Dick {n}"), 10.0 - f64::from(n), &["from_store"])
            })
            .collect();
        let feed = build_discover_feed(&recs, &taste, 20, &[]);
        assert_eq!(
            titles(&feed, "wish:castle"),
            vec!["Dick 1", "Dick 2", "Dick 3", "Dick 4", "Dick 5"]
        );
    }

    #[test]
    fn wished_titles_show_only_on_the_wishlist_shelf() {
        let mut wished = rec("Wanted", 50.0, &["author", "requests"]);
        wished.from_request = true;
        let recs = vec![wished, rec("By Ada", 2.0, &["author"])];
        let feed = build_discover_feed(&recs, &ada_taste(), 8, &[]);
        assert_eq!(ids(&feed), vec!["requests", "author:ada-author"]);
        assert_eq!(titles(&feed, "author:ada-author"), vec!["By Ada"]);
        assert_eq!(titles(&feed, "requests"), vec!["Wanted"]);
    }

    /// The wishlist row follows the viewer's taste, not how many people
    /// wished: a title three people want but nobody here likes comes after
    /// one that fits this person.
    #[test]
    fn the_wishlist_row_is_in_the_viewers_taste_order() {
        let mut popular = rec(
            "Popular",
            1.0 + 3.0 * crate::recommend::WISH_COUNT_WEIGHT,
            &["requests"],
        );
        popular.from_request = true;
        popular.wish_count = 3;
        let mut fitting = rec(
            "Fitting",
            9.0 + crate::recommend::WISH_COUNT_WEIGHT,
            &["requests"],
        );
        fitting.from_request = true;
        fitting.wish_count = 1;
        let feed = build_discover_feed(&[popular, fitting], &ShelfTaste::default(), 8, &[]);
        assert_eq!(titles(&feed, "requests"), vec!["Fitting", "Popular"]);
    }

    #[test]
    fn a_hidden_wishlist_keeps_wished_titles_off_top_picks() {
        let wished = Recommendation {
            from_request: true,
            ..rec("Wanted", 50.0, &["requests"])
        };
        let hidden = vec![String::from("requests")];
        let feed = build_discover_feed(&[wished], &ShelfTaste::default(), 8, &hidden);
        assert!(feed.shelves.is_empty(), "{:?}", ids(&feed));
    }

    #[test]
    fn every_wish_in_one_series_shows_on_the_wishlist_alone() {
        let wished = |title: &str| Recommendation {
            from_request: true,
            ..rec(title, 50.0, &["author", "requests"])
        };
        let recs = vec![
            wished("Book One"),
            wished("Book Two"),
            wished("Book Three"),
            rec("By Ada", 2.0, &["author"]),
        ];
        let feed = build_discover_feed(&recs, &ada_taste(), 8, &[]);
        assert_eq!(titles(&feed, "requests").len(), 3);
        for shelf in feed.shelves.iter().filter(|s| s.id != "requests") {
            for item in &shelf.items {
                assert!(!item.from_request, "{} on {}", item.title, shelf.id);
            }
        }
    }

    #[test]
    fn starter_genres_get_a_shelf_each() {
        let browsed = |title: &str, genre: &str| Recommendation {
            starter_genre: Some(genre.into()),
            series: None,
            ..rec(title, 2.0, &["starter_genre", "from_store"])
        };
        let recs = vec![
            browsed("Hobbit", "Fantasy"),
            browsed("Gone Girl", "Mystery & Thriller"),
        ];
        let feed = build_discover_feed(&recs, &ShelfTaste::default(), 8, &[]);
        assert_eq!(
            ids(&feed),
            vec!["starter_genre:fantasy", "starter_genre:mystery-thriller"]
        );
        assert_eq!(feed.shelves[0].title, "Popular in Fantasy");
    }

    /// Trapped in a Dating Sim and Dirty Girls stood second and third on
    /// "Popular in Action and Adventure" for a reader of neither kind.
    #[test]
    fn an_off_taste_title_is_on_no_genre_or_store_shelf() {
        let browsed = |title: &str, off_taste: bool| Recommendation {
            starter_genre: Some("Action and Adventure".into()),
            series: None,
            off_taste,
            ..rec(title, 2.0, &["genre", "starter_genre", "from_store"])
        };
        let recs = vec![
            browsed("Dirty Girls", true),
            browsed("The Lost Ranger", false),
        ];
        let page = ShelfLayout {
            depth: 200,
            first_screen: FIRST_SCREEN,
            min_items: 1,
        };
        let feed = build_discover_feed_with(&recs, &ShelfTaste::default(), page, &[], &[], &[]);
        assert!(titles(&feed, "starter_genre:action-and-adventure").contains(&"The Lost Ranger"));
        // Too few titles for any row leaves the Top picks fallback.
        let short = build_discover_feed_with(
            &recs,
            &ShelfTaste::default(),
            ShelfLayout::DISCOVER,
            &[],
            &[],
            &[],
        );
        assert_eq!(titles(&short, "top_picks"), ["The Lost Ranger"]);
        for shelf in feed.shelves.iter().chain(&short.shelves) {
            assert!(
                shelf.items.iter().all(|r| r.title != "Dirty Girls"),
                "{}",
                shelf.id
            );
        }
    }

    /// Someone who passes dramatisations over finds none under a genre they
    /// like, a browsed genre or a store, but still the one that goes on
    /// with a series they hold dramatised.
    #[test]
    fn a_passed_over_dramatisation_is_on_no_general_shelf() {
        let found = |title: &str, passed_over: bool| Recommendation {
            passed_over,
            starter_genre: Some("Fantasy".into()),
            seed_categories: Some("Fantasy".into()),
            ..rec(
                title,
                2.0,
                &["finish_series", "similar_taste", "genre", "from_store"],
            )
        };
        let recs = vec![found("Drama", true), found("Narration", false)];
        let taste = ShelfTaste {
            categories: HashMap::from([("fantasy".into(), ("Fantasy".into(), 9.0))]),
            ..ShelfTaste::default()
        };
        let page = ShelfLayout {
            depth: 200,
            first_screen: 0,
            min_items: 1,
        };
        let feed = build_discover_feed_with(&recs, &taste, page, &[], &[], &[]);
        assert_eq!(titles(&feed, "finish_series").len(), 2);
        for id in [
            "similar_taste",
            "genre:fantasy",
            "starter_genre:fantasy",
            "from_audible",
        ] {
            assert_eq!(titles(&feed, id), ["Narration"], "{id}");
        }
    }

    #[test]
    fn an_off_taste_title_is_on_its_own_series_and_author_rows_alone() {
        let battle = |title: &str, off_taste: bool| Recommendation {
            authors: Some("C.S. Lewis".into()),
            off_taste,
            ..rec(title, 2.0, &["finish_series", "because", "genre"])
        };
        let recs = vec![
            battle("The Last Battle", true),
            battle("Till We Fall", false),
        ];
        let mut taste = ShelfTaste::default();
        for name in ["Dennis E. Taylor", "C. S. Lewis"] {
            taste
                .authors
                .insert(person_key(name), (name.to_string(), 5.0));
        }
        let page = ShelfLayout {
            depth: 200,
            first_screen: FIRST_SCREEN,
            min_items: 1,
        };
        let feed = build_discover_feed_with(&recs, &taste, page, &[], &[], &[]);
        let rows: Vec<&str> = feed
            .shelves
            .iter()
            .filter(|s| s.items.iter().any(|r| r.title == "The Last Battle"))
            .map(|s| s.id.as_str())
            .collect();
        assert_eq!(rows, ["finish_series"]);
    }

    #[test]
    fn a_person_is_one_name_however_a_store_spells_it() {
        assert_eq!(person_key("C.S. Lewis"), person_key("C. S. Lewis"));
        assert_eq!(
            heading_key("author", "C.S. Lewis"),
            heading_key("author", "c. s. lewis")
        );
        assert_ne!(person_key("C.S. Lewis"), person_key("C.S. Forester"));
        assert_eq!(person_key("村上春樹"), "村上春樹");
        assert!(names_include(Some("Ann Author, C.S. Lewis"), "C. S. Lewis"));
    }

    #[test]
    fn leftovers_go_to_the_store_where_they_cost_the_subject_least() {
        let priced = |source: &str, list: Option<i64>, price: Option<i64>, member: Option<i64>| {
            crate::purchase::PurchaseHint {
                source: source.into(),
                product_id: "p".into(),
                list_price_cents: list,
                price_cents: price,
                member_price_cents: member,
                ..crate::purchase::PurchaseHint::link(source, "p", None, None)
            }
        };
        let mut r = rec("Priced", 2.0, &["from_store"]);
        r.purchase_hints = vec![
            priced("audible", None, Some(1_500), Some(900)),
            priced("libro", Some(1_000), Some(500), Some(500)),
        ];
        let recs = vec![r];
        // Nobody is a member: list prices, so Libro's 10.00 beats 15.00.
        let feed = build_discover_feed(&recs, &ShelfTaste::default(), 8, &[]);
        assert_eq!(ids(&feed), vec!["from_libro"]);
        // An Audible member pays 9.00 there, under Libro's list price.
        let mut taste = ShelfTaste::default();
        taste.linked_sources.insert("audible".into());
        let feed = build_discover_feed(&recs, &taste, 8, &[]);
        assert_eq!(ids(&feed), vec!["from_audible"]);
        // No price known: the card's own store.
        let plain = vec![rec("Plain", 1.0, &["from_store"])];
        let feed = build_discover_feed(&plain, &ShelfTaste::default(), 8, &[]);
        assert_eq!(ids(&feed), vec!["from_audible"]);
    }

    /// A feed of many long items is cut down until it fits its budget,
    /// keeping the best item of every shelf.
    #[test]
    fn a_large_feed_is_trimmed_to_its_budget() {
        let recs: Vec<Recommendation> = (0..240)
            .map(|i| Recommendation {
                description: Some("d".repeat(1_200)),
                ..rec(&format!("Book{i:03}"), f64::from(i), &["finish_series"])
            })
            .collect();
        let mut feed = build_discover_feed(&recs, &ShelfTaste::default(), 48, &[]);
        let before = serde_json::to_string(&feed).unwrap().len();
        let budget = 20_000;
        assert!(before > budget, "fixture is only {before} bytes");
        let json = encode_feed_within(&mut feed, budget).unwrap();
        assert!(json.len() <= budget, "{} bytes", json.len());
        let shelf = feed.shelves.first().expect("a shelf survives");
        assert_eq!(shelf.items[0].title, "Book239");
        let decoded: DiscoverFeed = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.shelves.len(), feed.shelves.len());
    }

    /// When four items per shelf are still too large, long descriptions are
    /// shortened before any shelf is dropped.
    #[test]
    fn descriptions_are_shortened_before_shelves_are_dropped() {
        let recs: Vec<Recommendation> = (0..4)
            .map(|i| Recommendation {
                description: Some("é".repeat(2_000)),
                ..rec(&format!("Book{i}"), f64::from(i), &["finish_series"])
            })
            .collect();
        let mut feed = build_discover_feed(&recs, &ShelfTaste::default(), 8, &[]);
        let shelves = feed.shelves.len();
        let budget = 6_000;
        let json = encode_feed_within(&mut feed, budget).unwrap();
        assert!(json.len() <= budget, "{} bytes", json.len());
        assert_eq!(feed.shelves.len(), shelves);
        let text = feed.shelves[0].items[0].description.as_deref().unwrap();
        assert_eq!(text.chars().count(), FIT_DESCRIPTION_CHARS + 1);
        assert!(text.ends_with('…'));
    }

    /// A feed under budget is encoded unchanged, and an impossible budget
    /// still terminates with an empty feed.
    #[test]
    fn a_small_feed_is_kept_and_a_tiny_budget_empties_it() {
        let recs = vec![rec("Book1", 1.0, &["finish_series"])];
        let mut feed = build_discover_feed(&recs, &ShelfTaste::default(), 8, &[]);
        let whole = serde_json::to_string(&feed).unwrap();
        assert_eq!(encode_feed_within(&mut feed, 1 << 20).unwrap(), whole);
        let json = encode_feed_within(&mut feed, 1).unwrap();
        assert!(feed.shelves.is_empty());
        assert_eq!(json, serde_json::to_string(&feed).unwrap());
    }

    /// Builds a shelf of `n` items titled `<id>-<index>`, best first.
    fn shelf(id: &str, n: usize, description: &str) -> DiscoverShelf {
        DiscoverShelf {
            total: 0,
            seeds: Vec::new(),
            id: id.into(),
            title: id.into(),
            subtitle: None,
            items: (0..n)
                .map(|i| Recommendation {
                    description: Some(description.into()),
                    ..rec(&format!("{id}-{i}"), 0.0, &[])
                })
                .collect(),
        }
    }

    /// Trimming keeps every shelf's leading items, shortens descriptions on
    /// every shelf, and drops shelves from the end, never the front.
    #[test]
    fn several_shelves_are_trimmed_from_the_end() {
        let long = "d".repeat(2_000);
        let mut feed = DiscoverFeed {
            shelves: vec![
                shelf("a", 12, &long),
                shelf("b", 12, &long),
                shelf("c", 12, &long),
            ],
            shelf_kinds: Vec::new(),
            state: None,
            computed_at: None,
            visibility: None,
        };
        let json = encode_feed_within(&mut feed, 6_000).unwrap();
        assert!(json.len() <= 6_000, "{} bytes", json.len());
        let ids: Vec<&str> = feed.shelves.iter().map(|s| s.id.as_str()).collect();
        assert!(!ids.is_empty() && ids.len() < 3, "{ids:?}");
        assert_eq!(ids, ["a", "b", "c"][..ids.len()]);
        for s in &feed.shelves {
            assert_eq!(s.items.len(), FIT_MIN_ITEMS);
            assert_eq!(s.items[0].title, format!("{}-0", s.id));
            let text = s.items[0].description.as_deref().unwrap();
            assert_eq!(text.chars().count(), FIT_DESCRIPTION_CHARS + 1);
        }

        let mut roomy = DiscoverFeed {
            shelves: vec![
                shelf("a", 12, "x"),
                shelf("b", 12, "x"),
                shelf("c", 12, "x"),
            ],
            shelf_kinds: Vec::new(),
            state: None,
            computed_at: None,
            visibility: None,
        };
        let whole = serde_json::to_string(&roomy).unwrap().len();
        encode_feed_within(&mut roomy, whole * 2 / 3).unwrap();
        assert_eq!(roomy.shelves.len(), 3);
        for s in &roomy.shelves {
            assert!(s.items.len() < 12 && s.items.len() >= FIT_MIN_ITEMS);
            assert_eq!(s.items[0].title, format!("{}-0", s.id));
        }
    }

    /// The demo feed measured on 2026-11-09: eleven shelves (eight full, three
    /// with only 3 or 4 candidates), about half the cards with a
    /// 1,600-character description, and the rest of a card near 1 KB. With
    /// 15 cards on a full shelf it is over the stored budget; shortening the
    /// descriptions alone brings it under, so every shelf keeps its cards and
    /// every reason.
    #[test]
    fn a_measured_feed_keeps_fifteen_cards_on_a_full_shelf() {
        let card = |shelf: usize, i: usize| Recommendation {
            description: i.is_multiple_of(2).then(|| "Blurb text. ".repeat(137)),
            reasons: (0..5)
                .map(|r| format!("reason {r} for this card, words"))
                .collect(),
            genres: Some("Science Fiction & Fantasy, Epic, Adventure, ".repeat(6)),
            cover_url: Some(format!(
                "https://covers.example/{shelf}/{i}/{}",
                "c".repeat(60)
            )),
            seed_categories: Some("Fiction, Fantasy, Epic".into()),
            ..rec(&format!("Book {shelf}-{i}"), 0.0, &[])
        };
        let mut feed = DiscoverFeed {
            shelves: [15, 15, 15, 15, 4, 15, 15, 15, 3, 15, 4]
                .into_iter()
                .enumerate()
                .map(|(n, len)| DiscoverShelf {
                    total: 0,
                    seeds: Vec::new(),
                    id: format!("shelf{n}"),
                    title: format!("Shelf {n}"),
                    subtitle: None,
                    items: (0..len).map(|i| card(n, i)).collect(),
                })
                .collect(),
            shelf_kinds: Vec::new(),
            state: None,
            computed_at: None,
            visibility: None,
        };
        let budget = 192 * 1024;
        let whole = serde_json::to_string(&serde_json::to_string(&feed).unwrap())
            .unwrap()
            .len();
        assert!(whole > budget, "fixture is only {whole} bytes");

        let json = encode_feed_within(&mut feed, budget).unwrap();
        assert!(serde_json::to_string(&json).unwrap().len() <= budget);
        let lens: Vec<usize> = feed.shelves.iter().map(|s| s.items.len()).collect();
        assert_eq!(lens, [15, 15, 15, 15, 4, 15, 15, 15, 3, 15, 4]);
        // Reasons and seed categories go before any description is cut.
        for shelf in &feed.shelves {
            assert_eq!(shelf.items[0].reasons.len(), FIT_REASONS);
            assert!(shelf.items[0].seed_categories.is_none());
        }
    }

    /// Past shortened descriptions, reasons and seed categories go before
    /// any card does.
    #[test]
    fn reasons_are_cut_before_cards() {
        let card = |i: usize| Recommendation {
            reasons: (0..40)
                .map(|r| format!("a fairly long reason number {r}"))
                .collect(),
            seed_categories: Some("Fiction, Fantasy".into()),
            ..rec(&format!("Book{i}"), 0.0, &[])
        };
        let mut feed = DiscoverFeed {
            shelves: vec![DiscoverShelf {
                total: 0,
                seeds: Vec::new(),
                id: "a".into(),
                title: "A".into(),
                subtitle: None,
                items: (0..8).map(card).collect(),
            }],
            shelf_kinds: Vec::new(),
            state: None,
            computed_at: None,
            visibility: None,
        };
        let whole = serde_json::to_string(&feed).unwrap().len();
        encode_feed_within(&mut feed, whole / 2).unwrap();
        let items = &feed.shelves[0].items;
        assert_eq!(items.len(), 8);
        assert!(items.iter().all(|c| c.reasons.len() == FIT_REASONS));
        assert!(items.iter().all(|c| c.seed_categories.is_none()));
    }

    /// The budget counts the feed as the database stores it, a JSON string,
    /// so quotes and backslashes count twice.
    #[test]
    fn the_budget_counts_escaped_bytes() {
        let mut feed = DiscoverFeed {
            shelves: vec![shelf("a", 8, &"\\\"\\".repeat(200))],
            shelf_kinds: Vec::new(),
            state: None,
            computed_at: None,
            visibility: None,
        };
        let budget = 16_000;
        let json = encode_feed_within(&mut feed, budget).unwrap();
        assert!(!feed.shelves.is_empty());
        let stored = serde_json::to_string(&json).unwrap();
        assert!(stored.len() <= budget, "{} bytes stored", stored.len());
        assert!(stored.len() > json.len() * 3 / 2);
    }

    #[test]
    fn builds_finish_and_because_shelves() {
        let recs = vec![
            rec("Book3", 30.0, &["finish_series"]),
            Recommendation {
                authors: Some("Other Writer".into()),
                reasons: vec![
                    "libro related to “Seed By Ada”".into(),
                    crate::recommend::SIMILAR_REASON.into(),
                ],
                categories: vec!["similar_taste".into()],
                ..rec("OtherBook", 18.0, &[])
            },
        ];
        let mut taste = ShelfTaste::default();
        taste
            .authors
            .insert("ada author".into(), ("Ada Author".into(), 5.0));
        taste
            .seed_authors_by_title
            .insert("seed by ada".into(), vec!["Ada Author".into()]);

        // Repeats allowed: the similar shelf takes OtherBook too.
        let layout = ShelfLayout {
            depth: 8,
            min_items: 1,
            first_screen: 0,
        };
        let feed = build_discover_feed_with(&recs, &taste, layout, &[], &[], &[]);
        assert!(feed.shelves.iter().any(|s| s.id == "finish_series"));
        assert!(feed
            .shelves
            .iter()
            .any(|s| s.id.starts_with("because:") && !s.items.is_empty()));
        assert!(!feed.shelf_kinds.is_empty());
    }

    #[test]
    fn the_similar_shelf_is_ordered_by_fit_not_by_who_wrote_the_book() {
        // A liked author's book outscores a closer fit by a stranger; the
        // shelf of similar titles still opens with the closer fit.
        let similar = |title: &str, score: f64, taste_points: f64| Recommendation {
            taste_points,
            authors: Some(format!("Author of {title}")),
            series: None,
            ..rec(title, score, &["similar_taste"])
        };
        let recs = vec![
            similar("By a liked author", 20.0, 1.6),
            similar("Closest", 7.0, 5.5),
            similar("Close", 6.0, 3.0),
            similar("Close too", 9.0, 3.0),
        ];
        let feed = build_discover_feed(&recs, &ShelfTaste::default(), 8, &[]);
        assert_eq!(
            titles(&feed, "similar_taste"),
            ["Closest", "Close", "Close too", "By a liked author"]
        );
        // No more than two by one author, however well the rest fit.
        let mut one_author = recs.clone();
        one_author.extend((0..4).map(|n| Recommendation {
            authors: Some("Prolific Writer, Co Author".into()),
            ..similar(&format!("Prolific {n}"), 30.0, 9.0 - f64::from(n))
        }));
        let feed = build_discover_feed(&one_author, &ShelfTaste::default(), 8, &[]);
        assert_eq!(
            titles(&feed, "similar_taste"),
            [
                "Prolific 0",
                "Prolific 1",
                "Closest",
                "Close",
                "Close too",
                "By a liked author"
            ]
        );
        let hidden = vec!["similar_taste".to_string()];
        let feed = build_discover_feed(&recs, &ShelfTaste::default(), 8, &hidden);
        assert!(titles(&feed, "similar_taste").is_empty());
    }

    /// The similar shelf and a store's shelf share their row out between
    /// the taste's interests by how much of the taste each is.
    #[test]
    fn taste_shelves_share_their_row_by_the_tastes_interests() {
        let fits = |title: &str, taste_points: f64, axis: usize, weight: f64| Recommendation {
            taste_points,
            taste_interest: Some(crate::taste_profile::RowInterest {
                axis,
                weight,
                pull: 1.0,
            }),
            authors: Some(format!("Author of {title}")),
            series: None,
            ..rec(title, taste_points, &["similar_taste"])
        };
        // Ships are three times as much of the taste as dragons, though
        // more books of dragons fit a little better.
        let mut recs: Vec<Recommendation> = (0..6_u8)
            .map(|n| fits(&format!("Dragons {n}"), 5.9 - 0.1 * f64::from(n), 0, 10.0))
            .collect();
        recs.extend(
            (0..4_u8).map(|n| fits(&format!("Ships {n}"), 5.2 - 0.1 * f64::from(n), 1, 30.0)),
        );
        let row = ["Ships 0", "Dragons 0", "Ships 1", "Ships 2"];
        let feed = build_discover_feed(&recs, &ShelfTaste::default(), 4, &[]);
        assert_eq!(titles(&feed, "similar_taste"), row);
        let stored: Vec<Recommendation> = recs
            .iter()
            .map(|r| Recommendation {
                categories: vec!["from_store".into()],
                ..r.clone()
            })
            .collect();
        let feed = build_discover_feed(&stored, &ShelfTaste::default(), 4, &[]);
        assert_eq!(titles(&feed, "from_audible"), row);
        // An interest whose books fit far worse takes no places.
        let mut far: Vec<Recommendation> = recs[..6].to_vec();
        far.extend((0..3_u8).map(|n| fits(&format!("Ships {n}"), 2.0, 1, 30.0)));
        let feed = build_discover_feed(&far, &ShelfTaste::default(), 4, &[]);
        assert_eq!(
            titles(&feed, "similar_taste"),
            ["Dragons 0", "Dragons 1", "Dragons 2", "Dragons 3"]
        );
    }

    /// Titles the series and author caps leave out take none of their
    /// interest's part of a row.
    #[test]
    fn a_shared_row_counts_only_the_titles_the_caps_keep() {
        let fits = |title: &str, axis: usize, weight: f64, pull: f32| Recommendation {
            taste_points: 6.0 * f64::from(pull),
            taste_interest: Some(crate::taste_profile::RowInterest { axis, weight, pull }),
            authors: Some(format!("Author of {title}")),
            series: None,
            ..rec(title, 6.0, &["from_store"])
        };
        // Three quarters of the taste is ships, whose best titles are one
        // long series; dragons are wishes and score higher.
        let mut recs: Vec<Recommendation> = (0..8)
            .map(|n| fits(&format!("Dragons {n}"), 0, 10.0, 1.0))
            .collect();
        recs.extend((0..6).map(|n| Recommendation {
            series: Some("Long Voyage".into()),
            authors: Some("One Writer".into()),
            ..fits(&format!("Voyage {n}"), 1, 30.0, 0.6)
        }));
        recs.extend((0..6).map(|n| fits(&format!("Ships {n}"), 1, 30.0, 0.6)));
        let ships = |id: &str, category: &str| {
            let recs: Vec<Recommendation> = recs
                .iter()
                .map(|r| Recommendation {
                    categories: vec![category.into()],
                    ..r.clone()
                })
                .collect();
            let feed = build_discover_feed(&recs, &ShelfTaste::default(), 8, &[]);
            let row = titles(&feed, id);
            assert_eq!(row.len(), 8, "{row:?}");
            row.iter().filter(|t| !t.starts_with("Dragons")).count()
        };
        assert_eq!(ships("from_audible", "from_store"), 6);
        assert_eq!(ships("similar_taste", "similar_taste"), 6);
    }

    /// Titles an earlier row opens with do not open a shared row, and the
    /// titles that open it instead count for their interests.
    #[test]
    fn a_shared_row_keeps_its_parts_after_its_fresh_opening() {
        let fits = |title: String, axis: usize, weight: f64, pull: f32| Recommendation {
            taste_points: 6.0 * f64::from(pull),
            taste_interest: Some(crate::taste_profile::RowInterest { axis, weight, pull }),
            authors: Some(format!("Author of {title}")),
            series: None,
            ..rec(&title, 6.0, &["similar_taste", "from_store"])
        };
        let mut recs: Vec<Recommendation> = (0..40)
            .map(|n| fits(format!("Dragons {n}"), 0, 10.0, 1.0))
            .collect();
        recs.extend((0..40).map(|n| fits(format!("Ships {n}"), 1, 30.0, 0.6)));
        let layout = ShelfLayout::DISCOVER;
        let feed = build_discover_feed_with(&recs, &ShelfTaste::default(), layout, &[], &[], &[]);
        let (similar, store) = (
            titles(&feed, "similar_taste"),
            titles(&feed, "from_audible"),
        );
        for row in [&similar, &store] {
            let ships = row[..20].iter().filter(|t| t.starts_with("Ships"));
            assert_eq!(ships.count(), 15, "{row:?}");
        }
        assert!(store[..FIRST_SCREEN]
            .iter()
            .all(|title| !similar[..FIRST_SCREEN].contains(title)));
    }

    /// Leaving a store out of Discover hides the shelves of its feeds, and
    /// nothing else.
    #[test]
    fn a_left_out_store_hides_its_feeds() {
        let hidden = hidden_shelves(
            vec!["genre".into()],
            &["bestsellers".into(), " Chirp ".into(), "  ".into()],
        );
        for id in ["genre:fantasy", "feed:bestsellers:top", "feed:chirp:deals"] {
            assert!(shelf_is_disabled(id, &hidden), "{id}");
        }
        for id in ["feed:libro:top", "feed:bestsellers2:top", "top_picks"] {
            assert!(!shelf_is_disabled(id, &hidden), "{id}");
        }
    }

    #[test]
    fn disabled_shelves_hide_kinds() {
        let recs = vec![
            rec("Book3", 30.0, &["finish_series"]),
            Recommendation {
                seed_categories: Some("Science Fiction".into()),
                candidate_source: Some("chirp".into()),
                categories: vec!["genre".into(), "from_store".into()],
                ..rec("DealBook", 12.0, &[])
            },
        ];
        let mut taste = ShelfTaste::default();
        taste
            .categories
            .insert("science fiction".into(), ("Science Fiction".into(), 4.0));
        taste.owned_sources.insert("chirp".into());

        let feed = build_discover_feed(
            &recs,
            &taste,
            8,
            &[
                String::from("finish_series"),
                String::from("genre"),
                String::from("from_store"),
                String::from("chirp_deals"),
            ],
        );
        assert!(!feed.shelves.iter().any(|s| s.id == "finish_series"));
        assert!(!feed.shelves.iter().any(|s| s.id.starts_with("genre:")));
        assert!(!feed.shelves.iter().any(|s| s.id.starts_with("from_")));
        assert!(!feed.shelves.iter().any(|s| s.id == "chirp_deals"));
    }

    /// A store edition of `source` with product id `product`.
    fn edition(source: &str, product: &str) -> crate::identity::StoreEdition {
        crate::identity::StoreEdition::new(source, product)
    }

    /// A feed shelf of `chirp` listing `products` in that order.
    fn chirp_feed(feed_id: &str, products: &[&str]) -> FeedShelf {
        FeedShelf {
            id: FeedShelf::shelf_id("chirp", feed_id),
            title: "Top deals".into(),
            subtitle: Some("Chirp".into()),
            ranks: products
                .iter()
                .zip(1..)
                .map(|(p, rank)| (("chirp".to_string(), (*p).to_string()), rank))
                .collect(),
            work_ranks: std::collections::HashMap::new(),
        }
    }

    #[test]
    fn a_card_of_a_listed_work_takes_the_works_rank() {
        let feed = FeedShelf {
            work_ranks: [("work-a".to_string(), 3_u32)].into_iter().collect(),
            ..chirp_feed("top", &["p1"])
        };
        let of_work = Recommendation {
            work_id: Some("work-a".into()),
            candidate_source: Some("libro".into()),
            candidate_product_id: Some("isbn".into()),
            ..rec("Listed work", 1.0, &[])
        };
        assert_eq!(feed.rank_of(&of_work), Some(3));
        // A store edition on the list ranks ahead of the work's rank.
        let both = Recommendation {
            candidate_source: Some("chirp".into()),
            candidate_product_id: Some("p1".into()),
            ..of_work.clone()
        };
        assert_eq!(feed.rank_of(&both), Some(1));
        let other = Recommendation {
            work_id: Some("work-b".into()),
            ..of_work
        };
        assert_eq!(feed.rank_of(&other), None);
    }

    #[test]
    fn a_feed_shelf_keeps_list_rank_order() {
        let mut recs: Vec<Recommendation> = (0..4_u8)
            .map(|n| Recommendation {
                candidate_source: Some("chirp".into()),
                candidate_product_id: Some(format!("p{n}")),
                // The best-scoring title is last on the list.
                ..rec(&format!("Deal {n}"), f64::from(n), &[])
            })
            .collect();
        // One title is on the list through another edition of its card.
        recs.push(Recommendation {
            candidate_source: Some("audible".into()),
            candidate_product_id: Some("B000".into()),
            store_editions: vec![edition("chirp", "p9")],
            ..rec("Other edition", 50.0, &[])
        });
        // A wished title stays on the wishlist alone.
        recs.push(Recommendation {
            candidate_source: Some("chirp".into()),
            candidate_product_id: Some("wished".into()),
            from_request: true,
            ..rec("Wished", 1.0, &[])
        });
        let feed = chirp_feed("top-deals", &["p3", "wished", "p9", "p0", "p2", "p1"]);
        let built = build_discover_feed_with(
            &recs,
            &ShelfTaste::default(),
            ShelfLayout::DISCOVER,
            &[],
            &[],
            std::slice::from_ref(&feed),
        );
        let shelf = built
            .shelves
            .iter()
            .find(|s| s.id == "feed:chirp:top-deals");
        // DISCOVER needs more titles than five.
        assert!(shelf.is_none());

        let built = build_discover_feed_with(
            &recs,
            &ShelfTaste::default(),
            ShelfLayout {
                min_items: 1,
                ..ShelfLayout::DISCOVER
            },
            &[],
            &[],
            std::slice::from_ref(&feed),
        );
        assert_eq!(
            titles(&built, "feed:chirp:top-deals"),
            ["Deal 3", "Other edition", "Deal 0", "Deal 2", "Deal 1"]
        );
        let shelf = built
            .shelves
            .iter()
            .find(|s| s.id == "feed:chirp:top-deals")
            .unwrap();
        assert_eq!(shelf.title, "Top deals");
        assert_eq!(shelf.subtitle.as_deref(), Some("Chirp"));
    }

    #[test]
    fn partitioned_feed_shelves_keep_titles_earlier_shelves_took() {
        let recs: Vec<Recommendation> = (0..4_u8)
            .map(|n| Recommendation {
                candidate_source: Some("chirp".into()),
                candidate_product_id: Some(format!("p{n}")),
                ..rec(&format!("Deal {n}"), f64::from(n), &["author"])
            })
            .collect();
        let top = chirp_feed("top-deals", &["p0", "p1", "p2", "p3"]);
        let free = chirp_feed("free-deals", &["p3", "p2"]);
        let built = build_discover_feed_with(
            &recs,
            &ShelfTaste::default(),
            ShelfLayout {
                min_items: 1,
                ..ShelfLayout::partitioned(5)
            },
            &[],
            &[],
            &[top, free],
        );
        // The author shelf took every title first; both lists keep theirs.
        assert_eq!(
            titles(&built, "feed:chirp:top-deals"),
            ["Deal 0", "Deal 1", "Deal 2", "Deal 3"]
        );
        assert_eq!(
            titles(&built, "feed:chirp:free-deals"),
            ["Deal 3", "Deal 2"]
        );
    }

    #[test]
    fn feed_shelves_hide_by_kind_by_id_and_by_the_old_deals_shelf() {
        assert!(shelf_is_disabled("feed:chirp:top-deals", &["feed".into()]));
        assert!(shelf_is_disabled(
            "feed:chirp:top-deals",
            &["feed:chirp:top-deals".into()]
        ));
        assert!(shelf_is_disabled(
            "feed:chirp:free-deals",
            &["chirp_deals".into()]
        ));
        assert!(!shelf_is_disabled(
            "feed:chirp:bestsellers",
            &["chirp_deals".into()]
        ));
        assert!(!shelf_is_disabled(
            "feed:chirp:top-deals",
            &["feed:chirp:free-deals".into()]
        ));
        assert!(
            !shelf_is_disabled("feed:chirp_books:top-deals", &["chirp_deals".into()]),
            "another storefront whose id starts with chirp keeps its deals"
        );
    }

    /// Titles with no series, so the series rule does not limit them.
    fn loose(prefix: &str, n: usize, categories: &[&str]) -> Vec<Recommendation> {
        (0..n)
            .map(|i| {
                let mut r = rec(
                    &format!("{prefix}{i}"),
                    100.0 - f64::from(u32::try_from(i).unwrap()),
                    categories,
                );
                r.series = None;
                r.series_index = None;
                r
            })
            .collect()
    }

    #[test]
    fn rows_may_repeat_titles_but_their_first_screens_do_not() {
        let recs = loose("T", 30, &["author", "from_store"]);
        let feed =
            build_discover_feed_with(&recs, &ada_taste(), ShelfLayout::DISCOVER, &[], &[], &[]);
        assert_eq!(ids(&feed), vec!["author:ada-author", "from_audible"]);
        let author = titles(&feed, "author:ada-author");
        let store = titles(&feed, "from_audible");
        assert_eq!(author.len(), 30, "a row keeps the whole shelf for See all");
        assert_eq!(
            &store[..FIRST_SCREEN],
            &author[FIRST_SCREEN..FIRST_SCREEN * 2]
        );
        assert!(
            store.contains(&"T0"),
            "past the first screen a title may repeat"
        );
        for shelf in &feed.shelves {
            assert_eq!(shelf.total, shelf.items.len());
        }
    }

    #[test]
    fn a_row_with_too_few_titles_is_left_out() {
        let mut recs = loose("G", MIN_ROW_ITEMS - 1, &["genre"]);
        for r in &mut recs {
            r.seed_categories = Some("Mystery".into());
        }
        let mut wish = rec("Asked for", 1.0, &["requests"]);
        wish.series = None;
        recs.push(wish);
        let mut taste = ShelfTaste::default();
        taste
            .categories
            .insert("mystery".into(), ("Mystery".into(), 3.0));
        let feed = build_discover_feed_with(&recs, &taste, ShelfLayout::DISCOVER, &[], &[], &[]);
        assert!(
            !feed.shelves.iter().any(|s| s.id.starts_with("genre:")),
            "{:?}",
            ids(&feed)
        );
        assert_eq!(
            titles(&feed, "requests"),
            vec!["Asked for"],
            "short rows may hold one"
        );
    }

    #[test]
    fn top_picks_shows_even_a_short_row_when_nothing_else_does() {
        let short = loose("T", 3, &[]);
        let feed = build_discover_feed_with(
            &short,
            &ShelfTaste::default(),
            ShelfLayout::DISCOVER,
            &[],
            &[],
            &[],
        );
        assert_eq!(ids(&feed), ["top_picks"]);
    }

    #[test]
    fn every_shelf_id_fits_a_see_all_request() {
        let long = "A Very Long Title ".repeat(30);
        let other = format!("{long} but different");
        for id in [
            wish_shelf_id(&long),
            format!("author:{}", slugish(&long.to_lowercase())),
            format!("starter_genre:{}", genre_slug(&format!("{long} ü"))),
        ] {
            assert!(
                crate::shelf_request::ShelfId::parse(&id).is_ok(),
                "{id} ({} bytes)",
                id.len()
            );
        }
        assert_ne!(wish_shelf_id(&long), wish_shelf_id(&other));
        assert_eq!(slugish("More from Jane Doe"), "more-from-jane-doe");
    }

    #[test]
    fn publication_dates_compare_as_days() {
        assert_eq!(publication_day("2024-01-31"), Some((2024, 1, 31)));
        assert_eq!(publication_day("2024-01-31T00:00:00Z"), Some((2024, 1, 31)));
        assert_eq!(publication_day("12/31/2023"), Some((2023, 12, 31)));
        assert_eq!(publication_day("31.12.2023"), Some((2023, 12, 31)));
        assert_eq!(publication_day("2024-03"), Some((2024, 3, 0)));
        assert_eq!(publication_day("2024"), Some((2024, 0, 0)));
        assert_eq!(publication_day("soon"), None);
        assert_eq!(publication_day("2024-13"), None);
        let mut items = loose("D", 3, &[]);
        items[0].published_at = Some("12/31/2023".into());
        items[1].published_at = Some("01/01/2024".into());
        items[2].published_at = Some("someday".into());
        order_shelf(&mut items, ShelfSort::Newest);
        let order: Vec<&str> = items.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(order, ["D1", "D0", "D2"]);
    }

    #[test]
    fn the_wishlist_row_stops_at_the_shelf_depth() {
        let mut recs = loose("W", SHELF_DEPTH + 5, &["requests"]);
        recs.extend(loose("S", 10, &["from_store"]));
        let feed = build_discover_feed_with(
            &recs,
            &ShelfTaste::default(),
            ShelfLayout::DISCOVER,
            &[],
            &[],
            &[],
        );
        assert_eq!(titles(&feed, "requests").len(), SHELF_DEPTH);
        assert!(titles(&feed, "from_audible")
            .iter()
            .all(|t| t.starts_with('S')));
    }

    #[test]
    fn first_screens_are_handed_out_again_after_cards_are_dropped() {
        let shared = loose("T", 10, &[]);
        let mut a = shared.clone();
        a.drain(..2);
        let mut b = shared.clone();
        b.rotate_left(5);
        let mut feed = DiscoverFeed {
            shelves: vec![
                DiscoverShelf {
                    id: "author:a".into(),
                    title: "A".into(),
                    subtitle: None,
                    total: a.len(),
                    items: a,
                    seeds: Vec::new(),
                },
                DiscoverShelf {
                    id: "from_audible".into(),
                    title: "B".into(),
                    subtitle: None,
                    total: b.len(),
                    items: b,
                    seeds: Vec::new(),
                },
            ],
            ..Default::default()
        };
        reopen_first_screens(&mut feed);
        let first = titles(&feed, "author:a");
        assert_eq!(&first[..FIRST_SCREEN], ["T2", "T3", "T4", "T5", "T6", "T7"]);
        // The second shelf has only four titles the first does not open
        // with, so it keeps those alone.
        assert_eq!(titles(&feed, "from_audible"), ["T8", "T9", "T0", "T1"]);
    }

    #[test]
    fn a_feed_shelf_keeps_its_list_order_when_first_screens_are_handed_out_again() {
        let shared = loose("T", 10, &[]);
        let list = shared.clone();
        let mut feed = DiscoverFeed {
            shelves: vec![
                DiscoverShelf {
                    id: "author:a".into(),
                    title: "A".into(),
                    subtitle: None,
                    total: shared.len(),
                    items: shared,
                    seeds: Vec::new(),
                },
                DiscoverShelf {
                    id: "feed:test:top".into(),
                    title: "Top".into(),
                    subtitle: None,
                    total: list.len(),
                    items: list,
                    seeds: Vec::new(),
                },
            ],
            ..Default::default()
        };
        reopen_first_screens(&mut feed);
        // Every title of the list opens an earlier shelf, yet the list
        // keeps all of them, number 1 first.
        assert_eq!(
            titles(&feed, "feed:test:top"),
            ["T0", "T1", "T2", "T3", "T4", "T5", "T6", "T7", "T8", "T9"]
        );
    }

    #[test]
    fn the_cli_feed_keeps_named_shelves_ahead_of_similar_taste() {
        let recs = loose("T", 10, &["author", "similar_taste"]);
        let cli = build_discover_feed(&recs, &ada_taste(), 12, &[]);
        assert_eq!(ids(&cli), ["author:ada-author"]);
    }

    #[test]
    fn a_shown_heading_keeps_its_row_unless_clearly_outweighed() {
        let names: HashMap<String, (String, f64)> = [("Ann", 5.0), ("Bea", 4.5), ("Cy", 3.0)]
            .into_iter()
            .map(|(name, weight)| (name.to_lowercase(), (name.to_string(), weight)))
            .collect();
        let none = HashSet::new();
        assert_eq!(sticky_headings(&names, 1, "author", &none), ["Ann"]);
        let shown_bea: HashSet<&str> = ["author:bea"].into_iter().collect();
        assert_eq!(sticky_headings(&names, 1, "author", &shown_bea), ["Bea"]);
        let at_margin: HashMap<String, (String, f64)> = [("Ann", 5.0), ("Bea", 4.0)]
            .into_iter()
            .map(|(name, weight)| (name.to_lowercase(), (name.to_string(), weight)))
            .collect();
        assert_eq!(
            sticky_headings(&at_margin, 1, "author", &shown_bea),
            ["Ann"],
            "exactly 1.25 times heavier replaces it"
        );
        let shown_cy: HashSet<&str> = ["author:cy"].into_iter().collect();
        assert_eq!(
            sticky_headings(&names, 1, "author", &shown_cy),
            ["Ann"],
            "Ann weighs more than 1.25 times Cy"
        );
    }

    #[test]
    fn a_shown_wish_keeps_its_row_while_it_stays_near_the_top() {
        let wishes: Vec<String> = (0..8).map(|n| format!("Wish {n}")).collect();
        let none = HashSet::new();
        assert_eq!(
            sticky_wishes(&wishes, &none),
            ["Wish 0", "Wish 1", "Wish 2"]
        );
        let shown = wish_shelf_id("Wish 6");
        let previous: HashSet<&str> = [shown.as_str()].into_iter().collect();
        assert_eq!(
            sticky_wishes(&wishes, &previous),
            ["Wish 0", "Wish 1", "Wish 6"]
        );
    }

    #[test]
    fn a_shelf_can_be_ordered_for_see_all() {
        let mut items = loose("S", 3, &[]);
        items[0].length_minutes = Some(300);
        items[1].length_minutes = Some(90);
        items[0].published_at = Some("2020-01-01".into());
        items[2].published_at = Some("2024-05-01".into());
        items[1].purchase_hints = vec![crate::purchase::PurchaseHint {
            price_cents: Some(499),
            ..crate::purchase::PurchaseHint::link("audible", "p", None, None)
        }];
        items[2].purchase_hints = vec![crate::purchase::PurchaseHint {
            list_price_cents: Some(1999),
            ..crate::purchase::PurchaseHint::link("audible", "p", None, None)
        }];
        let order = |sort| {
            let mut sorted = items.clone();
            order_shelf(&mut sorted, sort);
            sorted.into_iter().map(|r| r.title).collect::<Vec<_>>()
        };
        assert_eq!(order(ShelfSort::Best), ["S0", "S1", "S2"]);
        assert_eq!(order(ShelfSort::Newest), ["S2", "S0", "S1"]);
        assert_eq!(order(ShelfSort::Price), ["S1", "S2", "S0"]);
        assert_eq!(order(ShelfSort::Shortest), ["S1", "S0", "S2"]);
        assert_eq!(order(ShelfSort::Longest), ["S0", "S1", "S2"]);
    }

    #[test]
    fn genre_and_store_and_deals_shelves() {
        let recs = vec![
            Recommendation {
                seed_categories: Some("Mystery".into()),
                candidate_source: Some("libro".into()),
                categories: vec!["genre".into(), "from_store".into()],
                ..rec("MysteryBook", 15.0, &[])
            },
            // Matches no personal shelf, so the Libro shelf shows it.
            Recommendation {
                candidate_source: Some("libro".into()),
                series: None,
                ..rec("JustLibro", 2.0, &["from_store"])
            },
        ];
        let mut taste = ShelfTaste::default();
        taste
            .categories
            .insert("mystery".into(), ("Mystery".into(), 3.0));
        taste.owned_sources.insert("libro".into());

        let feed = build_discover_feed(&recs, &taste, 8, &[]);
        assert!(feed.shelves.iter().any(|s| s.id.starts_with("genre:")));
        assert!(feed.shelves.iter().any(|s| s.id == "from_libro"));
    }

    #[test]
    fn requests_shelf_keeps_wishers() {
        use bookclerk_library::QueueWisher;
        let mut r = rec("Wished Book", 12.0, &["requests"]);
        r.from_request = true;
        r.wish_count = 2;
        r.wishers = vec![
            QueueWisher {
                display_name: Some("Ada".into()),
                identity_id: Some(1),
                ..Default::default()
            },
            QueueWisher {
                display_name: Some("Bob".into()),
                identity_id: Some(2),
                ..Default::default()
            },
        ];
        let feed = build_discover_feed(&[r], &ShelfTaste::default(), 8, &[]);
        let shelf = feed
            .shelves
            .iter()
            .find(|s| s.id == "requests")
            .expect("requests shelf");
        assert_eq!(shelf.items[0].wishers.len(), 2);
        assert_eq!(shelf.items[0].wish_count, 2);
    }
}
