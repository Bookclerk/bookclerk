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
    /// Ordered collection of child entries for this response.
    pub items: Vec<Recommendation>,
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
    format!("{kind}:{}", name.to_lowercase())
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
        for name in heading_names(&self.authors, AUTHOR_SHELVES.max(BECAUSE_SHELVES)) {
            shown.insert(heading_key("author", name));
        }
        for name in heading_names(&self.narrators, 1) {
            shown.insert(heading_key("narrator", name));
        }
        for name in heading_names(&self.categories, GENRE_SHELVES) {
            shown.insert(heading_key("genre", name));
        }
        for title in self.wish_titles.iter().take(WISH_SHELVES) {
            shown.insert(heading_key("wish", title));
        }
        self.heading_works.retain(|key, _| shown.contains(key));
    }

    /// The works recorded behind the heading `key`; empty when none are.
    fn works_behind(&self, key: &str) -> Vec<String> {
        self.heading_works.get(key).cloned().unwrap_or_default()
    }
}

/// Maximum items kept on one Discover shelf after score sort and de-dupe.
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

/// Shelf kinds Discover can emit (for config / UI ignore lists).
#[must_use]
pub fn shelf_kind_catalog() -> Vec<ShelfKindInfo> {
    vec![
        kind("finish_series", "Finish these series"),
        kind("keep_listening", "Pick up where you left off"),
        kind("wish", "Because you wishlisted {Title}"),
        kind("author", "More from {Author}"),
        kind("because", "If you like {Author}"),
        kind("narrator", "Narrated by {Narrator}"),
        kind("genre", "Because you like {Genre}"),
        kind("starter_genre", "Popular in {Genre}"),
        kind("similar_taste", "Similar to your books and wishes"),
        kind("chirp_deals", "Chirp deals"),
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

/// How a shelf orders titles of equal key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ties {
    /// They keep the order the recommendations came in.
    Kept,
    /// The highest whole score first; equal on that too, they keep their
    /// order.
    ByScore,
}

/// How a shelf treats several titles of one series.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SeriesRule {
    /// At most [`SERIES_CAP`] titles per series; the rest wait for another shelf.
    Cap,
    /// [`Self::Cap`], and at most [`AUTHOR_CAP`] titles by one author, for
    /// a shelf that is about what books are like and not who wrote them.
    CapAuthors,
    /// Every title may stay, but series take turns so the top of the shelf
    /// shows several of them rather than one in a row.
    Interleave,
}

/// Partitions scored recommendations into Discover shelves.
///
/// Every title lands on one shelf. Shelves claim titles in the order they
/// are built: the wishlist first, then the series shelves, the
/// subject's wishes, authors, narrators, genres, starter genres, similar
/// taste, Chirp deals, then one shelf per store for whatever is left, each
/// title under the store where it costs the subject least (member price on
/// stores they have an account with, list price elsewhere, its own store
/// when no price is known). A wished title shows on the wishlist shelf alone.
/// Shelves other than the series shelves and the wishlist keep at most
/// [`SERIES_CAP`] titles of one series; those rotate between series instead.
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
    let cap = per_shelf.clamp(4, SHELF_CAP);
    // Shelf id -> the works its heading is named from.
    let mut seeds: HashMap<String, Vec<String>> = HashMap::new();
    let mut builder = FeedBuilder {
        recs,
        cap,
        disabled: disabled_shelves,
        claimed: HashSet::new(),
        shelves: Vec::new(),
    };

    // The wishlist opens the page: what people want comes before what the
    // stores suggest, and a wished title shows there alone. The row is in
    // the viewer's own taste order: the shared wish-count boost orders the
    // Wishlist page's global queue, not this person's Discover. Every wish
    // shows, however many share a series: the series take turns. Wished
    // titles past the shelf's size are claimed too, so they never reach
    // another shelf.
    let wished = |r: &Recommendation| has_category(r, "requests") || r.from_request;
    let wishlist = builder.take_by(wished, SeriesRule::Interleave, taste_only_score, Ties::Kept);
    builder.claimed.extend(
        recs.iter()
            .filter(|r| wished(r))
            .map(recommendation_map_key),
    );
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
        "keep_listening",
        "Pick up where you left off",
        Some("Series you’re actively listening to"),
        |r| has_category(r, "keep_listening"),
        SeriesRule::Interleave,
    );

    // Titles the stores found from the subject's own wishes, newest wish first.
    for wish in taste.wish_titles.iter().take(WISH_SHELVES) {
        let id = format!("wish:{}", slugish(&wish.to_lowercase()));
        seeds.insert(id.clone(), taste.works_behind(&heading_key("wish", wish)));
        builder.push(
            &id,
            &format!("Because you wishlisted {wish}"),
            Some("Related to a title on your wishlist"),
            |r| seeded_by_wish(r, wish),
            SeriesRule::Cap,
        );
    }

    // More from top liked authors.
    let mut authors: Vec<_> = taste.authors.values().cloned().collect();
    authors.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    for (display, _) in authors.into_iter().take(AUTHOR_SHELVES) {
        let key = display.to_lowercase();
        let id = format!("author:{}", slugish(&key));
        seeds.insert(
            id.clone(),
            taste.works_behind(&heading_key("author", &display)),
        );
        let title = format!("More from {display}");
        builder.push(
            &id,
            &title,
            Some("Because you’ve liked their work"),
            |r| has_category(r, "author") && names_include(r.authors.as_deref(), &display),
            SeriesRule::Cap,
        );
    }

    // “If you like X, try these” — related/similar hits that are not by X.
    let mut because_authors: Vec<_> = taste.authors.values().cloned().collect();
    because_authors.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    for (display, _) in because_authors.into_iter().take(BECAUSE_SHELVES) {
        let id = format!("because:{}", slugish(&display.to_lowercase()));
        seeds.insert(
            id.clone(),
            taste.works_behind(&heading_key("author", &display)),
        );
        let title = format!("If you like {display}");
        builder.push(
            &id,
            &title,
            Some("Related titles and similar tastes — new voices"),
            |r| because_you_like(r, &display, taste),
            SeriesRule::Cap,
        );
    }

    // Narrators you love.
    let mut narrators: Vec<_> = taste.narrators.values().cloned().collect();
    narrators.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    if let Some((display, _)) = narrators.into_iter().next() {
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
    let mut categories: Vec<_> = taste.categories.values().cloned().collect();
    categories.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    for (display, _) in categories.into_iter().take(GENRE_SHELVES) {
        let id = format!("genre:{}", slugish(&display.to_lowercase()));
        seeds.insert(
            id.clone(),
            taste.works_behind(&heading_key("genre", &display)),
        );
        builder.push(
            &id,
            &format!("Because you like {display}"),
            Some("Genre and subject overlap from titles you’ve finished"),
            |r| category_overlap(r, &display),
            SeriesRule::Cap,
        );
    }

    // Ordered by how well a title fits the taste by meaning, not by its
    // whole score: a liked author or narrator adds more points than a fit
    // does, and would fill this shelf with that one person's books. A
    // taste built on one author's books fits that author's other books
    // best, so the shelf also takes no more than [`AUTHOR_CAP`] by one
    // author; "More from {Author}" is the shelf for those. Titles of equal
    // fit keep the order they were given in.
    if !shelf_is_disabled("similar_taste", disabled_shelves) {
        let items = builder.take_by(
            |r| has_category(r, "similar_taste"),
            SeriesRule::CapAuthors,
            |r| r.taste_points,
            Ties::Kept,
        );
        builder.push_items(
            "similar_taste",
            "Similar to your books and wishes",
            Some("Embedding / taste overlap"),
            items,
        );
    }

    // Genres the stores were browsed by (the genres the taste leans to,
    // and the starter genres while it is thin): one shelf per genre, best
    // title first.
    for genre in starter_genres(recs) {
        let id = format!("starter_genre:{}", genre_slug(&genre));
        builder.push(
            &id,
            &format!("Popular in {genre}"),
            Some("Popular in the stores, ranked for you"),
            |r| {
                r.starter_genre
                    .as_deref()
                    .is_some_and(|g| g.eq_ignore_ascii_case(&genre))
            },
            SeriesRule::Cap,
        );
    }

    builder.push(
        "chirp_deals",
        "Chirp deals right now",
        Some("Top and free deals from Chirp"),
        |r| has_category(r, "chirp_deals"),
        SeriesRule::Cap,
    );

    // Whatever is left goes under the store where it costs the subject
    // least; the stores already in the library come first.
    let placed: HashMap<String, String> = recs
        .iter()
        .filter(|r| !builder.claimed.contains(&recommendation_map_key(r)))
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
    // a genre label or a popular list. Titles of equal fit (none, for a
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
            SeriesRule::Cap,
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
    // even when that shelf is hidden.
    let mut top: Vec<Recommendation> = if shelves.is_empty() {
        recs.iter().filter(|r| !wished(r)).cloned().collect()
    } else {
        Vec::new()
    };
    if !top.is_empty() && !shelf_is_disabled("top_picks", disabled_shelves) {
        top.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        top.truncate(cap);
        shelves.push(DiscoverShelf {
            id: String::from("top_picks"),
            title: String::from("Top picks for you"),
            subtitle: Some(String::from("Best overall matches right now")),
            items: top,
            seeds: Vec::new(),
        });
    }

    DiscoverFeed {
        shelves,
        shelf_kinds: shelf_kind_catalog(),
        state: None,
        computed_at: None,
    }
}

/// Builds the shelves of one feed, claiming each title for the first shelf
/// that takes it.
struct FeedBuilder<'a> {
    /// Every scored recommendation.
    recs: &'a [Recommendation],
    /// Most items per shelf.
    cap: usize,
    /// Shelf ids the subject hides.
    disabled: &'a [String],
    /// Map keys of the titles a shelf has already taken.
    claimed: HashSet<String>,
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

impl FeedBuilder<'_> {
    /// Takes the best unclaimed titles that satisfy `pred`, at most `cap`,
    /// and claims them.
    fn take(
        &mut self,
        pred: impl Fn(&Recommendation) -> bool,
        rule: SeriesRule,
    ) -> Vec<Recommendation> {
        self.take_by(pred, rule, |r| r.score, Ties::Kept)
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
        let mut sorted: Vec<&Recommendation> = self
            .recs
            .iter()
            .filter(|r| pred(r) && !self.claimed.contains(&recommendation_map_key(r)))
            .collect();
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
        let picked = match rule {
            SeriesRule::Cap => cap_series(&sorted, self.cap, None),
            SeriesRule::CapAuthors => {
                cap_series(&varied(&sorted, self.cap, &key), self.cap, Some(AUTHOR_CAP))
            }
            SeriesRule::Interleave => interleave_series(&sorted, self.cap),
        };
        for r in &picked {
            self.claimed.insert(recommendation_map_key(r));
        }
        picked
    }

    /// Adds the shelf of the best unclaimed titles that satisfy `pred`,
    /// unless it is hidden or would be empty.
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

    /// Adds a shelf of titles already taken, unless it is hidden or empty.
    fn push_items(
        &mut self,
        id: &str,
        title: &str,
        subtitle: Option<&str>,
        items: Vec<Recommendation>,
    ) {
        if items.is_empty() || shelf_is_disabled(id, self.disabled) {
            return;
        }
        self.shelves.push(DiscoverShelf {
            id: id.to_string(),
            title: title.to_string(),
            subtitle: subtitle.map(str::to_string),
            items,
            seeds: Vec::new(),
        });
    }
}

/// `sorted` (best first by `key`) with its first `row` places shared
/// between the interests of the taste: at most half of them go to titles
/// that fit the same taste axis best while titles of another axis fit
/// nearly as well ([`crate::taste_profile::varied_order`]). Titles that
/// fit no axis keep their places.
fn varied<'a>(
    sorted: &[&'a Recommendation],
    row: usize,
    key: &impl Fn(&Recommendation) -> f64,
) -> Vec<&'a Recommendation> {
    let ranked: Vec<(f32, Option<usize>)> = sorted
        .iter()
        .map(|r| {
            // Points of a ranking are small numbers: nothing is lost.
            #[allow(clippy::cast_possible_truncation)]
            let score = key(r) as f32;
            (score, r.taste_axis)
        })
        .collect();
    crate::taste_profile::varied_order(&ranked, row, 0.0)
        .into_iter()
        .map(|at| sorted[at])
        .collect()
}

/// The series a title belongs to, as a comparison key, when it names one.
fn series_key(r: &Recommendation) -> Option<String> {
    r.series
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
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
            .map(|name| name.to_lowercase())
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
fn names_include(names: Option<&str>, name: &str) -> bool {
    names
        .map(|list| {
            split_people(list)
                .iter()
                .any(|n| n.eq_ignore_ascii_case(name))
        })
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
fn store_display_name(source: &str) -> String {
    match source {
        "audible" => String::from("Audible"),
        "libro" => String::from("Libro.fm"),
        "chirp" => String::from("Chirp"),
        "graphicaudio" => String::from("GraphicAudio"),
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
    if r.from_request || has_category(r, "author") {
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
    if r.authors
        .as_deref()
        .map(|a| {
            split_people(a)
                .iter()
                .any(|n| n.eq_ignore_ascii_case(liked_author))
        })
        .unwrap_or(false)
    {
        return false;
    }

    let liked = liked_author.to_lowercase();
    // Seeded from a title by that author (related / series expand).
    let from_their_seed = r.reasons.iter().any(|origin_line| {
        // origins look like `libro related to “Title”` — match seed title map.
        for (seed_title, authors) in &taste.seed_authors_by_title {
            if !authors.iter().any(|a| a.eq_ignore_ascii_case(liked_author)) {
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

/// Lowercase ASCII slug used in shelf ids (`More from Jane Doe` → `jane-doe`).
fn slugish(s: &str) -> String {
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
/// A stored feed is one database cell, and the database plugins refuse a
/// cell or result over their `maxResultBytes` (256 KiB for the first-party
/// adapters). They count a row as JSON, where the feed is itself a JSON
/// string, so every quote and backslash in it takes two bytes and a control
/// character six. The budget is checked against that escaped form, which
/// is never shorter than the feed itself.
///
/// What the page does not show goes first, so shelves keep their cards: the
/// descriptions are shortened to [`FIT_DESCRIPTION_CHARS`] (they were 42%
/// of a measured demo feed), then each card keeps [`FIT_REASONS`] reasons
/// and loses `seed_categories`. Only then is every shelf cut, a round at a
/// time, to three quarters of the longest shelf, down to
/// [`FIT_MIN_ITEMS`], and last shelves are dropped from the end. The top of
/// each shelf is kept, since shelves are sorted best first.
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
        if !extras_cut {
            extras_cut = true;
            for item in feed.shelves.iter_mut().flat_map(|s| s.items.iter_mut()) {
                item.reasons.truncate(FIT_REASONS);
                item.seed_categories = None;
            }
            continue;
        }
        let longest = feed
            .shelves
            .iter()
            .map(|s| s.items.len())
            .max()
            .unwrap_or(0);
        if longest > FIT_MIN_ITEMS {
            let cap = (longest * 3 / 4).max(FIT_MIN_ITEMS);
            for shelf in &mut feed.shelves {
                shelf.items.truncate(cap);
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
        // (all of them here), the wishes that head a shelf.
        taste.wish_titles = (0..=WISH_SHELVES).map(|n| format!("Wish {n}")).collect();
        let last = heading_key("wish", &format!("Wish {WISH_SHELVES}"));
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
        for shelf in &feed.shelves {
            assert_eq!(shelf.items[0].reasons.len(), 5);
            let text = shelf.items[0].description.as_deref().unwrap();
            assert_eq!(text.chars().count(), FIT_DESCRIPTION_CHARS + 1);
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
                seeds: Vec::new(),
                id: "a".into(),
                title: "A".into(),
                subtitle: None,
                items: (0..8).map(card).collect(),
            }],
            shelf_kinds: Vec::new(),
            state: None,
            computed_at: None,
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
                    format!("{} (sim 0.40)", crate::recommend::SIMILAR_REASON),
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

        let feed = build_discover_feed(&recs, &taste, 8, &[]);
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

    #[test]
    fn the_similar_shelf_shares_its_row_between_the_tastes_interests() {
        let similar = |title: &str, taste_points: f64, axis: usize| Recommendation {
            taste_points,
            taste_axis: Some(axis),
            authors: Some(format!("Author of {title}")),
            series: None,
            ..rec(title, taste_points, &["similar_taste"])
        };
        // Six titles of one interest fit a little better than three of
        // another: of a row of four, each interest gets two.
        let mut recs: Vec<Recommendation> = (0..6_u8)
            .map(|n| similar(&format!("Dragons {n}"), 5.9 - 0.1 * f64::from(n), 0))
            .collect();
        recs.extend((0..3_u8).map(|n| similar(&format!("Ships {n}"), 5.2 - 0.1 * f64::from(n), 1)));
        let feed = build_discover_feed(&recs, &ShelfTaste::default(), 4, &[]);
        assert_eq!(
            titles(&feed, "similar_taste"),
            ["Dragons 0", "Dragons 1", "Ships 0", "Ships 1"]
        );
        // A second interest that fits far worse does not take the places.
        let mut far: Vec<Recommendation> = recs[..6].to_vec();
        far.extend((0..3_u8).map(|n| similar(&format!("Ships {n}"), 2.0, 1)));
        let feed = build_discover_feed(&far, &ShelfTaste::default(), 4, &[]);
        assert_eq!(
            titles(&feed, "similar_taste"),
            ["Dragons 0", "Dragons 1", "Dragons 2", "Dragons 3"]
        );
    }

    #[test]
    fn disabled_shelves_hide_kinds() {
        let recs = vec![
            rec("Book3", 30.0, &["finish_series"]),
            Recommendation {
                seed_categories: Some("Science Fiction".into()),
                candidate_source: Some("chirp".into()),
                categories: vec!["genre".into(), "from_store".into(), "chirp_deals".into()],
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
