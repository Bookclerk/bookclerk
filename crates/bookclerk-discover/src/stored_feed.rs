//! The stored form of a ranked Discover feed: card references joined to the
//! candidate pool when the page reads them.
//!
//! A ranked feed is stored as one `discover_feeds` cell, and the database
//! plugins cap one cell (and one result) at 256 KiB. Most of a card's bytes
//! are shared catalog metadata (the description above all) that the
//! subject's `discover_candidates` rows already hold. So the stored feed
//! keeps what is personal to the subject (shelves, order, score, reasons,
//! shelf tags, prices, wishers) plus the card's identity (title, authors,
//! series, ids), and leaves out each metadata field that reading it back
//! from the pool gives again. The pool is the subject's candidates joined
//! with their listings in the shared catalog pool (`store_listings`), so
//! the text a card leaves out is stored once for every subject. [`join_feed`] puts those fields back when the
//! page reads the feed.
//!
//! A card refers to its storefront editions, `(source, product_id)`, not to
//! a row id, so the stored format did not change when the metadata moved
//! from per-subject candidate rows to the shared listing pool: only
//! [`CandidatePool`] did.
//!
//! The rule is exact: a field is left out only when [`pool_value`] returns
//! the same value for it, and [`join_feed`] fills a missing field from the
//! same lookup. A card whose pool row is gone by the time the page reads it
//! (a newer fetch replaced it; the feed is then ranked again) shows without
//! those fields until the new ranking lands.

use std::collections::HashMap;

use bookclerk_library::StoredCandidate;

use crate::candidates::StorefrontCandidate;
use crate::pool::candidate_from_stored;
use crate::recommend::Recommendation;
use crate::shelves::{fit_feed_within, DiscoverFeed};

/// Format of the stored feed this release writes and reads.
///
/// A stored feed with another format (or none: the full cards an older
/// release stored) does not decode, counts as missing and is ranked again.
pub const STORED_FEED_FORMAT: u32 = 4;

/// A stored feed as written: the format tag beside the feed, whose cards
/// leave out the metadata the pool holds.
///
/// Each distinct card is stored once in `cards`, and every shelf lists the
/// cards it holds, in order, as indexes into it (`refs`), so a title on
/// several shelves costs its bytes once.
#[derive(serde::Deserialize)]
struct StoredFeedEnvelope {
    /// Stored feed format; must be [`STORED_FEED_FORMAT`].
    format: u32,
    /// The shelves, each with `refs` in place of its `items`.
    feed: serde_json::Value,
    /// Every distinct card the shelves hold, pool metadata left out.
    #[serde(default)]
    cards: Vec<serde_json::Value>,
    /// What the feed was scored by; absent from a feed stored before
    /// feeds recorded it.
    #[serde(default)]
    scored: Option<ScoringContext>,
    /// Shelf id -> the works its heading is named from
    /// ([`crate::shelves::DiscoverShelf::seeds`]); shelves with none are
    /// left out.
    #[serde(default)]
    seeds: std::collections::BTreeMap<String, Vec<String>>,
}

/// What a stored feed was scored by: the three things besides the
/// candidates that decide a card's score, each versioned on its own.
///
/// A feed whose context differs from the subject's current one was scored
/// by an earlier taste, earlier choices or an earlier release's rules.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScoringContext {
    /// Revision of the stored taste (and its profile) the feed was ranked
    /// by: `discover_tastes.revision`, which grows by one with each
    /// published taste. `None` when no stored taste was read.
    pub profile_revision: Option<i64>,
    /// Digest of the person's axis choices the profile was weighed by:
    /// 16 hex characters over each chosen axis and how much it counts, in
    /// axis id order. The same for everyone who chose nothing.
    pub choices_revision: String,
    /// The ranking policy version the scores follow
    /// ([`crate::RANKING_POLICY_VERSION`]).
    pub ranking_policy: u32,
    /// The taste input revisions read before the ranking read anything
    /// else: the choices, the visibility rules and the evidence it ranked
    /// under are at least this new. `None` for a feed stored before feeds
    /// recorded it, which cannot be told current.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inputs: Option<bookclerk_library::TasteInputFence>,
    /// Digest of the ranking options the feed was ranked with
    /// (`ranking_options_digest`). `None` for a feed stored before feeds
    /// recorded it, which is always ranked again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ranked_with: Option<String>,
    /// A digest of what the candidate pool showed on the feed's cards
    /// when it was ranked: their catalog metadata and the prices still
    /// current then (`shown_digest`). `None` for a feed stored before
    /// feeds recorded it, which is then ranked again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shown: Option<String>,
    /// A digest of every candidate the ranking read, as it read them
    /// (`candidates_digest`): authors, series, prices still current and
    /// all, for cards shown or not. `None` for a feed stored before feeds
    /// recorded it, which is then ranked again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidates: Option<String>,
    /// A digest of the wishlist queue the ranking read (`queue_digest`):
    /// its wished works with their store editions and prices. `None` for a
    /// feed stored before feeds recorded it, which is then ranked again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue: Option<String>,
    /// A digest of the store feed shelves the ranking read
    /// (`feed_shelves_digest`): each feed's heading and the ranks of the
    /// store editions it lists. A feed another patron's fetch refreshed
    /// with new ranks moves it. `None` for a feed stored before feeds
    /// recorded it, which is then ranked again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feeds: Option<String>,
    /// Some of the texts that were ranked without a vector, so without
    /// similarity to the taste, by their hash (the key their vector is
    /// stored under), at most `MISSING_VECTOR_SAMPLE`. Empty when every
    /// text the ranking measured had one. A feed that names any is ranked
    /// again once their vectors can be had.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing_vectors: Vec<String>,
}

/// Most texts without a vector a stored feed names
/// ([`ScoringContext::missing_vectors`]). Missing texts are embedded in
/// hash order, so the first few are the first to get a vector.
pub const MISSING_VECTOR_SAMPLE: usize = 8;

impl ScoringContext {
    /// The context of a ranking by the taste at `profile_revision`, weighed
    /// by `choices`, under this release's ranking policy.
    ///
    /// An axis's name is not part of the digest, since it moves no score,
    /// and neither is an axis left at its usual importance.
    #[must_use]
    pub fn of(
        profile_revision: Option<bookclerk_library::TasteRevision>,
        choices: &bookclerk_library::TasteChoices,
    ) -> Self {
        use sha2::Digest as _;
        let mut digest = sha2::Sha256::new();
        for choice in &choices.axes {
            match choice.importance {
                bookclerk_library::TasteImportance::Usual => {}
                bookclerk_library::TasteImportance::Less
                | bookclerk_library::TasteImportance::More => {
                    digest.update(choice.axis_id.as_str().as_bytes());
                    digest.update([0]);
                    digest.update(choice.importance.as_str().as_bytes());
                    digest.update([0]);
                }
            }
        }
        let mut choices_revision = hex::encode(digest.finalize());
        choices_revision.truncate(16);
        Self {
            profile_revision: profile_revision.map(bookclerk_library::TasteRevision::get),
            choices_revision,
            ranking_policy: crate::RANKING_POLICY_VERSION,
            inputs: None,
            ranked_with: None,
            shown: None,
            candidates: None,
            queue: None,
            feeds: None,
            missing_vectors: Vec::new(),
        }
    }

    /// This context, of a ranking that measured the texts with hashes
    /// `missing` without a vector; the first `MISSING_VECTOR_SAMPLE` in
    /// hash order are kept.
    #[must_use]
    pub fn lacking_vectors(self, mut missing: Vec<String>) -> Self {
        missing.sort();
        missing.truncate(MISSING_VECTOR_SAMPLE);
        Self {
            missing_vectors: missing,
            ..self
        }
    }

    /// This context, of a ranking that read the store feed shelves
    /// `feeds` digests (`feed_shelves_digest`).
    #[must_use]
    pub fn listing(self, feeds: String) -> Self {
        Self {
            feeds: Some(feeds),
            ..self
        }
    }

    /// This context, of a ranking that read the wishlist queue `queue`
    /// digests (`queue_digest`).
    #[must_use]
    pub fn queued(self, queue: String) -> Self {
        Self {
            queue: Some(queue),
            ..self
        }
    }

    /// This context, of a ranking that read the candidates `candidates`
    /// digests (`candidates_digest`).
    #[must_use]
    pub fn reading(self, candidates: String) -> Self {
        Self {
            candidates: Some(candidates),
            ..self
        }
    }

    /// This context, of a ranking whose cards the pool showed as `shown`
    /// (`shown_digest`).
    #[must_use]
    pub fn showing(self, shown: String) -> Self {
        Self {
            shown: Some(shown),
            ..self
        }
    }

    /// This context, of a ranking with `opts` (`ranking_options_digest`).
    #[must_use]
    pub fn ranked_with(self, opts: &crate::RecommendOptions) -> Self {
        Self {
            ranked_with: Some(ranking_options_digest(opts)),
            ..self
        }
    }

    /// This context, of a ranking that read the taste input revisions as
    /// `inputs` before it read anything else.
    #[must_use]
    pub fn read_at(self, inputs: bookclerk_library::TasteInputFence) -> Self {
        Self {
            inputs: Some(inputs),
            ..self
        }
    }

    /// The guard a feed with this context is stored under; `None` when
    /// the context names no taste or no input revisions.
    #[must_use]
    pub fn guard(&self) -> Option<bookclerk_library::FeedGuard> {
        Some(bookclerk_library::FeedGuard {
            inputs: self.inputs?,
            profile: bookclerk_library::TasteRevision::new(self.profile_revision?),
        })
    }
}

/// A digest of the ranking options that change what a ranking stores:
/// 16 hex characters over the card limit, the vector space, the region,
/// the listening and storefront switches and the GraphicAudio filter.
///
/// Options a ranking ignores (hidden shelves, purchase hints, fetch
/// budgets) are left out, so changing them ranks nothing again.
#[must_use]
pub fn ranking_options_digest(opts: &crate::RecommendOptions) -> String {
    use sha2::Digest as _;
    let mut digest = sha2::Sha256::new();
    let mut part = |text: &str| {
        digest.update(text.as_bytes());
        digest.update([0]);
    };
    part(&opts.limit.to_string());
    part(&opts.vectors.space.model);
    part(&opts.vectors.space.revision);
    part(&opts.vectors.space.packs);
    part(&opts.region);
    part(opts.external_user_id.as_deref().unwrap_or(""));
    part(if opts.include_listening { "1" } else { "0" });
    for provider in &opts.listening_providers {
        part(provider);
    }
    part("|");
    part(if opts.fetch_storefront_candidates {
        "1"
    } else {
        "0"
    });
    part(if opts.exclude_graphicaudio_series_sets {
        "1"
    } else {
        "0"
    });
    part(if opts.embeddings_enabled { "1" } else { "0" });
    let mut out = hex::encode(digest.finalize());
    out.truncate(16);
    out
}

/// A digest of what a stored feed shows: its shelves, cards and heading
/// seeds, with what it was scored by left out, so two rankings that
/// store the same shelves under newer revisions digest alike.
///
/// # Returns
///
/// `None` when `json` is not a stored feed.
#[must_use]
pub fn feed_content_digest(json: &str) -> Option<String> {
    use sha2::Digest as _;
    let mut value: serde_json::Value = serde_json::from_str(json).ok()?;
    value.as_object_mut()?.remove("scored");
    Some(hex::encode(sha2::Sha256::digest(
        value.to_string().as_bytes(),
    )))
}

/// A stored feed as read back.
#[derive(Debug, Clone)]
pub struct DecodedFeed {
    /// The shelves, without their pool metadata yet.
    pub feed: DiscoverFeed,
    /// What the feed was scored by, when it recorded that.
    pub scored: Option<ScoringContext>,
}

/// The subject's stored candidates, by storefront edition.
#[derive(Debug, Default)]
pub struct CandidatePool {
    /// `(source, product_id)` of each row's primary edition → its candidate.
    /// Rows are read oldest fetch first, so the newest row wins a tie.
    by_edition: HashMap<(String, String), StorefrontCandidate>,
    /// `(source, product_id)` of each row's primary edition → the work its
    /// listing's edition belongs to, when it has one.
    work_by_edition: HashMap<(String, String), String>,
}

impl CandidatePool {
    /// Builds the pool from the subject's stored candidates.
    ///
    /// # Arguments
    ///
    /// * `rows` - The subject's candidates joined with their listings,
    ///   oldest fetch first.
    ///
    /// # Returns
    ///
    /// The candidates keyed by their storefront edition.
    #[must_use]
    pub fn from_rows(rows: &[StoredCandidate]) -> Self {
        let now = chrono::Utc::now();
        let mut by_edition = HashMap::with_capacity(rows.len());
        let mut work_by_edition = HashMap::new();
        for row in rows {
            let c = candidate_from_stored(row, now);
            let key = (c.source.clone(), c.product_id.clone());
            match &row.listing.work_id {
                Some(work) => {
                    work_by_edition.insert(key.clone(), work.clone());
                }
                None => {
                    work_by_edition.remove(&key);
                }
            }
            by_edition.insert(key, c);
        }
        Self {
            by_edition,
            work_by_edition,
        }
    }

    /// The work behind one card: that of the first of its store editions
    /// (its own edition first) whose pooled listing has a work.
    ///
    /// # Arguments
    ///
    /// * `card` - The card to look up.
    ///
    /// # Returns
    ///
    /// The `works.id`, or `None` when no pooled edition of the card has one.
    pub(crate) fn work_for(&self, card: &Recommendation) -> Option<&str> {
        Self::edition_keys(card)
            .into_iter()
            .find_map(|(source, product)| {
                self.work_by_edition
                    .get(&(source.to_owned(), product.to_owned()))
                    .map(String::as_str)
            })
    }

    /// A card's store editions as pool keys, its own edition first, then its
    /// other store editions in card order, without repeats.
    pub(crate) fn edition_keys(card: &Recommendation) -> Vec<(&str, &str)> {
        let mut keys: Vec<(&str, &str)> = Vec::with_capacity(card.store_editions.len() + 1);
        if let (Some(source), Some(product)) = (
            card.candidate_source.as_deref(),
            card.candidate_product_id.as_deref(),
        ) {
            keys.push((source, product));
        }
        for edition in &card.store_editions {
            let key = (edition.source.as_str(), edition.product_id.as_str());
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        keys
    }

    /// The pool rows behind one card, the card's own edition first, then its
    /// other store editions in card order.
    ///
    /// # Arguments
    ///
    /// * `card` - The card to look up.
    ///
    /// # Returns
    ///
    /// The matching candidates; empty when none is stored.
    fn rows_for<'a>(&'a self, card: &Recommendation) -> Vec<&'a StorefrontCandidate> {
        Self::edition_keys(card)
            .into_iter()
            .filter_map(|(source, product)| {
                self.by_edition
                    .get(&(source.to_owned(), product.to_owned()))
            })
            .collect()
    }
}

/// The first value a field has among `rows`, in order.
///
/// # Arguments
///
/// * `rows` - Pool rows behind a card, from [`CandidatePool::rows_for`].
/// * `get` - Reads the field from one candidate.
///
/// # Returns
///
/// The field's value from the first row that has one.
fn pool_value<'a, T: ?Sized>(
    rows: &[&'a StorefrontCandidate],
    get: impl Fn(&'a StorefrontCandidate) -> Option<&'a T>,
) -> Option<&'a T> {
    rows.iter().find_map(|c| get(c))
}

/// Applies `$action!(card_field, candidate_field)` to every metadata field
/// the pool holds for a card. Each pair names a `Recommendation` field and
/// the `StorefrontCandidate` field it is copied from when a card is ranked.
macro_rules! pool_fields {
    ($action:ident) => {
        $action!(cover_url, cover_url);
        $action!(subtitle, subtitle);
        $action!(description, description);
        $action!(publisher, publisher);
        $action!(published_at, published_at);
        $action!(genres, categories);
        $action!(language, language);
        $action!(narrators, narrators);
    };
}

/// A digest of what `pool` shows on the cards of `feed`: each card's
/// catalog metadata, length and price as the pool holds them now (a price
/// older than the pool's offer age is already left off). Stored with a
/// ranking, it tells a later read that a cover, a description or a price
/// on a shown card moved although the shelves did not. The count of pooled
/// rows behind each card is part of it, so a deleted row moves it too.
///
/// # Arguments
///
/// * `feed` - The feed, stored or just ranked; only its cards' edition
///   keys are read, so a stripped card digests like the full one.
/// * `pool` - The subject's candidate pool.
///
/// # Returns
///
/// 16 hex characters.
#[must_use]
pub fn shown_digest(feed: &DiscoverFeed, pool: &CandidatePool) -> String {
    use sha2::Digest as _;
    let mut digest = sha2::Sha256::new();
    let mut part = |text: Option<&str>| {
        if let Some(text) = text {
            digest.update([1]);
            digest.update(text.as_bytes());
        }
        digest.update([0]);
    };
    for card in feed.shelves.iter().flat_map(|shelf| &shelf.items) {
        let rows = pool.rows_for(card);
        // How many pooled rows stand behind the card, so a row deleted
        // from under a card that shows no pooled field still moves it.
        part(Some(&rows.len().to_string()));
        macro_rules! shown {
            ($field:ident, $from:ident) => {
                part(pool_value(&rows, |c| c.$from.as_deref()));
            };
        }
        pool_fields!(shown);
        part(
            pool_value(&rows, |c| c.length_minutes.as_ref())
                .map(ToString::to_string)
                .as_deref(),
        );
        part(
            pool_value(&rows, |c| c.price_cents.as_ref())
                .map(ToString::to_string)
                .as_deref(),
        );
        part(pool_value(&rows, |c| c.currency.as_deref()));
        part(pool_value(&rows, |c| c.price_label.as_deref()));
    }
    let mut out = hex::encode(digest.finalize());
    out.truncate(16);
    out
}

/// A digest of the candidates a ranking of `scope` reads from `rows` at
/// `now`: each row of that scope as the ranking sees it (a price older than
/// the pool's offer age already left off) with its pooled work, in the
/// order the ranking reads them (the first of two rows that merge wins).
/// A row written, changed, deleted or moved, or an offer that ages out,
/// moves it.
///
/// # Arguments
///
/// * `rows` - The subject's stored candidates joined with their listings.
/// * `scope` - The seed scope the ranking reads.
/// * `now` - When the ranking reads them.
///
/// # Returns
///
/// 16 hex characters.
#[must_use]
pub fn candidates_digest(
    rows: &[StoredCandidate],
    scope: bookclerk_library::SeedScope,
    now: chrono::DateTime<chrono::Utc>,
) -> String {
    use sha2::Digest as _;
    // In the order the ranking reads them: where two rows merge into one
    // card, the first one's fields win, so the order is input too.
    let mut digest = sha2::Sha256::new();
    for row in rows
        .iter()
        .filter(|row| crate::linked::ranked_in(row, scope))
    {
        let c = candidate_from_stored(row, now);
        let text = serde_json::to_string(&(&c, &row.listing.work_id)).unwrap_or_default();
        digest.update(text.as_bytes());
        digest.update([0]);
    }
    let mut out = hex::encode(digest.finalize());
    out.truncate(16);
    out
}

/// A digest of the wishlist queue a ranking reads: every entry as the
/// library lists it, prices and store editions included, in its order.
///
/// # Arguments
///
/// * `queue` - The global request queue
///   ([`bookclerk_library::LibraryStore::list_global_request_queue`]).
///
/// # Returns
///
/// 16 hex characters.
#[must_use]
pub fn queue_digest(queue: &[bookclerk_library::GlobalQueueEntry]) -> String {
    use sha2::Digest as _;
    let mut digest = sha2::Sha256::new();
    for entry in queue {
        digest.update(serde_json::to_string(entry).unwrap_or_default().as_bytes());
        digest.update([0]);
    }
    let mut out = hex::encode(digest.finalize());
    out.truncate(16);
    out
}

/// A digest of the store feed shelves a ranking read: 16 hex characters
/// over each shelf's id, title and subtitle and its ranks by store
/// edition. Shelves count in the order given (the order they are shown
/// in); each shelf's ranks count in edition order, so the map's own order
/// does not matter.
///
/// # Arguments
///
/// * `feeds` - The feed shelves, as `feed_shelves` built them.
///
/// # Returns
///
/// The digest.
#[must_use]
pub fn feed_shelves_digest(feeds: &[crate::shelves::FeedShelf]) -> String {
    use sha2::Digest as _;
    let mut digest = sha2::Sha256::new();
    // Shelves are hashed in the order given, the order they are shown in,
    // so a store that reorders its feeds moves the digest.
    for shelf in feeds {
        for part in [
            shelf.id.as_str(),
            shelf.title.as_str(),
            shelf.subtitle.as_deref().unwrap_or(""),
        ] {
            digest.update(part.as_bytes());
            digest.update([0]);
        }
        let mut ranks: Vec<(&(String, String), &u32)> = shelf.ranks.iter().collect();
        ranks.sort();
        for ((source, product), rank) in ranks {
            digest.update(source.as_bytes());
            digest.update([0]);
            digest.update(product.as_bytes());
            digest.update([0]);
            digest.update(rank.to_le_bytes());
        }
        digest.update([2]);
        let mut work_ranks: Vec<(&String, &u32)> = shelf.work_ranks.iter().collect();
        work_ranks.sort();
        for (work, rank) in work_ranks {
            digest.update(work.as_bytes());
            digest.update([0]);
            digest.update(rank.to_le_bytes());
        }
        digest.update([1]);
    }
    let mut out = hex::encode(digest.finalize());
    out.truncate(16);
    out
}

/// Leaves out of `card` each metadata field the pool gives back unchanged.
///
/// # Arguments
///
/// * `card` - The card to shorten.
/// * `pool` - The subject's candidate pool.
fn strip_card(card: &mut Recommendation, pool: &CandidatePool) {
    // Read-time only: a branch that stops listing a title must drop off
    // the card on the next read.
    card.available_through.clear();
    let rows = pool.rows_for(card);
    if rows.is_empty() {
        return;
    }
    macro_rules! strip {
        ($field:ident, $from:ident) => {
            if card.$field.is_some()
                && card.$field.as_deref() == pool_value(&rows, |c| c.$from.as_deref())
            {
                card.$field = None;
            }
        };
    }
    pool_fields!(strip);
    if card.length_minutes.is_some()
        && card.length_minutes.as_ref() == pool_value(&rows, |c| c.length_minutes.as_ref())
    {
        card.length_minutes = None;
    }
}

/// Fills each missing metadata field of `card` from the pool.
///
/// # Arguments
///
/// * `card` - The card read from a stored feed.
/// * `pool` - The subject's candidate pool.
fn join_card(card: &mut Recommendation, pool: &CandidatePool) {
    let rows = pool.rows_for(card);
    if rows.is_empty() {
        return;
    }
    macro_rules! join {
        ($field:ident, $from:ident) => {
            if card.$field.is_none() {
                card.$field = pool_value(&rows, |c| c.$from.as_deref()).map(str::to_owned);
            }
        };
    }
    pool_fields!(join);
    if card.length_minutes.is_none() {
        card.length_minutes = pool_value(&rows, |c| c.length_minutes.as_ref()).copied();
    }
}

/// Removes the `null` fields of each shelf and card in an encoded feed.
///
/// Every field a shelf or card leaves out is an `Option`, which decodes as `None`
/// when absent, so dropping the `null` keeps the stored feed small without
/// changing what it decodes to.
///
/// # Arguments
///
/// * `feed` - The feed encoded as a JSON value.
fn drop_null_card_fields(feed: &mut serde_json::Value) {
    let Some(shelves) = feed.get_mut("shelves").and_then(|s| s.as_array_mut()) else {
        return;
    };
    for shelf in shelves {
        if let Some(fields) = shelf.as_object_mut() {
            fields.retain(|_, value| !value.is_null());
        }
        let Some(items) = shelf.get_mut("items").and_then(|i| i.as_array_mut()) else {
            continue;
        };
        for item in items {
            if let Some(card) = item.as_object_mut() {
                card.retain(|_, value| !value.is_null());
            }
        }
    }
}

/// Encodes one feed in the stored form.
///
/// # Arguments
///
/// * `feed` - The feed, with pool fields already left out.
/// * `scored` - What it was scored by, when known.
///
/// # Returns
///
/// The JSON stored in `discover_feeds.feed_json`.
///
/// # Errors
///
/// Returns the JSON error when the feed does not serialize.
fn encode_envelope(
    feed: &DiscoverFeed,
    scored: Option<&ScoringContext>,
) -> Result<String, serde_json::Error> {
    let mut value = serde_json::to_value(feed)?;
    drop_null_card_fields(&mut value);
    // Each distinct card once; shelves name theirs by index.
    let mut cards: Vec<serde_json::Value> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    if let Some(shelves) = value.get_mut("shelves").and_then(|s| s.as_array_mut()) {
        for shelf in shelves {
            let Some(fields) = shelf.as_object_mut() else {
                continue;
            };
            let items = match fields.remove("items") {
                Some(serde_json::Value::Array(items)) => items,
                _ => Vec::new(),
            };
            fields.remove("total");
            let refs: Vec<usize> = items
                .into_iter()
                .map(|card| {
                    let key = card.to_string();
                    *index.entry(key).or_insert_with(|| {
                        cards.push(card);
                        cards.len() - 1
                    })
                })
                .collect();
            fields.insert("refs".into(), serde_json::to_value(refs)?);
        }
    }
    let mut envelope = serde_json::json!({
        "format": STORED_FEED_FORMAT,
        "feed": value,
        "cards": cards,
    });
    if let (Some(scored), Some(fields)) = (scored, envelope.as_object_mut()) {
        fields.insert("scored".into(), serde_json::to_value(scored)?);
    }
    let seeds: std::collections::BTreeMap<&str, &[String]> = feed
        .shelves
        .iter()
        .filter(|shelf| !shelf.seeds.is_empty())
        .map(|shelf| (shelf.id.as_str(), shelf.seeds.as_slice()))
        .collect();
    if let (false, Some(fields)) = (seeds.is_empty(), envelope.as_object_mut()) {
        fields.insert("seeds".into(), serde_json::to_value(seeds)?);
    }
    serde_json::to_string(&envelope)
}

/// Encodes a ranked feed for storage, leaving out what the pool holds and
/// keeping the result within `budget` bytes once stored.
///
/// The budget is a backstop: with pool metadata left out a feed is a small
/// fraction of the cell limit, and only a feed that still exceeds it is
/// shortened as [`fit_feed_within`] describes.
///
/// # Arguments
///
/// * `feed` - The ranked feed; its cards lose their pool fields.
/// * `pool` - The subject's candidate pool the feed was ranked from.
/// * `scored` - What the feed was scored by, stored beside it.
/// * `budget` - Most bytes the stored feed may take as an escaped JSON string.
///
/// # Returns
///
/// The JSON to store.
///
/// # Errors
///
/// Returns the JSON error when the feed does not serialize.
pub fn encode_stored_feed(
    feed: &mut DiscoverFeed,
    pool: &CandidatePool,
    scored: Option<&ScoringContext>,
    budget: usize,
) -> Result<String, serde_json::Error> {
    for card in feed.shelves.iter_mut().flat_map(|s| s.items.iter_mut()) {
        strip_card(card, pool);
    }
    // The scoring context records what the pool shows on the cards kept,
    // after any are cut to fit.
    fit_feed_within(feed, budget, |feed| {
        let scored = scored.map(|s| s.clone().showing(shown_digest(feed, pool)));
        encode_envelope(feed, scored.as_ref())
    })
}

/// Decodes a stored feed, without its pool metadata yet.
///
/// # Arguments
///
/// * `json` - `discover_feeds.feed_json`.
///
/// # Returns
///
/// `None` when it is not a feed of [`STORED_FEED_FORMAT`].
#[must_use]
pub fn decode_stored_feed(json: &str) -> Option<DecodedFeed> {
    let mut envelope = serde_json::from_str::<StoredFeedEnvelope>(json).ok()?;
    if envelope.format != STORED_FEED_FORMAT {
        return None;
    }
    // Put each shelf's cards back from their indexes; an index past the
    // end means the feed is damaged, and it reads as missing.
    if let Some(shelves) = envelope
        .feed
        .get_mut("shelves")
        .and_then(|s| s.as_array_mut())
    {
        for shelf in shelves {
            let fields = shelf.as_object_mut()?;
            let refs: Vec<usize> = match fields.remove("refs") {
                Some(refs) => serde_json::from_value(refs).ok()?,
                None => Vec::new(),
            };
            let items = refs
                .iter()
                .map(|&at| envelope.cards.get(at).cloned())
                .collect::<Option<Vec<_>>>()?;
            fields.insert("total".into(), serde_json::Value::from(items.len()));
            fields.insert("items".into(), serde_json::Value::Array(items));
        }
    }
    let mut feed: DiscoverFeed = serde_json::from_value(envelope.feed).ok()?;
    for shelf in &mut feed.shelves {
        if let Some(works) = envelope.seeds.get(&shelf.id) {
            shelf.seeds.clone_from(works);
        }
    }
    Some(DecodedFeed {
        feed,
        scored: envelope.scored,
    })
}

/// Whether any card of `feed` may have pool metadata to join.
///
/// # Arguments
///
/// * `feed` - A decoded stored feed.
///
/// # Returns
///
/// `true` when a card names a storefront edition.
#[must_use]
pub fn feed_needs_pool(feed: &DiscoverFeed) -> bool {
    feed.shelves
        .iter()
        .flat_map(|s| &s.items)
        .any(|card| card.candidate_product_id.is_some() || !card.store_editions.is_empty())
}

/// Puts the pool metadata back on every card of a decoded stored feed.
///
/// # Arguments
///
/// * `feed` - The decoded feed.
/// * `pool` - The subject's candidate pool as it is now.
///
/// A card a linked install sent whose pool row is gone (expired, or its
/// link left) is dropped, so the person never sees a pick its sender stopped
/// naming.
pub fn join_feed(feed: &mut DiscoverFeed, pool: &CandidatePool) {
    for shelf in &mut feed.shelves {
        let before = shelf.items.len();
        shelf.items.retain(|card| {
            !card
                .candidate_source
                .as_deref()
                .is_some_and(|source| source.starts_with(bookclerk_library::LINKED_SOURCE_PREFIX))
                || !pool.rows_for(card).is_empty()
        });
        shelf.total = shelf.total.saturating_sub(before - shelf.items.len());
        for card in &mut shelf.items {
            join_card(card, pool);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::StoreEdition;
    use crate::shelves::DiscoverShelf;
    use bookclerk_library::SeedScope;

    /// A pool candidate with every metadata field set.
    fn candidate(source: &str, product: &str, description: &str) -> StorefrontCandidate {
        serde_json::from_value(serde_json::json!({
            "source": source,
            "product_id": product,
            "title": format!("Title {product}"),
            "authors": "Ada Author",
            "narrators": "Nia Narrator",
            "cover_url": format!("https://covers.example/{product}.jpg"),
            "subtitle": "A Subtitle",
            "description": description,
            "publisher": "Pub House",
            "length_minutes": 600,
            "published_at": "2020-01-02",
            "categories": "Fantasy, Epic",
            "language": "en",
            "origin": "related",
        }))
        .unwrap()
    }

    /// The card a ranking makes from `c`.
    fn card_from(c: &StorefrontCandidate) -> Recommendation {
        Recommendation {
            title: c.title.clone(),
            authors: c.authors.clone(),
            narrators: c.narrators.clone(),
            candidate_source: Some(c.source.clone()),
            candidate_product_id: Some(c.product_id.clone()),
            store_editions: vec![StoreEdition::new(&c.source, &c.product_id)],
            cover_url: c.cover_url.clone(),
            subtitle: c.subtitle.clone(),
            description: c.description.clone(),
            publisher: c.publisher.clone(),
            length_minutes: c.length_minutes,
            published_at: c.published_at.clone(),
            genres: c.categories.clone(),
            language: c.language.clone(),
            score: 1.5,
            reasons: vec!["matches liked author (Ada Author)".into()],
            categories: vec!["author".into()],
            ..Default::default()
        }
    }

    /// A stored row whose listing holds `c`'s catalog fields.
    fn row(c: &StorefrontCandidate) -> StoredCandidate {
        let now = chrono::Utc::now();
        StoredCandidate {
            store_key: c.source.clone(),
            source: c.source.clone(),
            listing: bookclerk_library::CatalogListingRecord {
                id: format!("{}:{}", c.source, c.product_id),
                plugin_key: c.source.clone(),
                marketplace: String::from("us"),
                product_id: c.product_id.clone(),
                edition_id: String::from("e"),
                work_id: None,
                expression_id: None,
                expression_kind: None,
                title: c.title.clone(),
                categories: c.categories.clone(),
                detail: bookclerk_library::ListingDetail {
                    subtitle: c.subtitle.clone(),
                    authors: c.authors.clone(),
                    narrators: c.narrators.clone(),
                    series: c.series.clone(),
                    series_index: c.series_index.clone(),
                    description: c.description.clone(),
                    publisher: c.publisher.clone(),
                    published_at: c.published_at.clone(),
                    length_minutes: c.length_minutes,
                    language: c.language.clone(),
                    cover_url: c.cover_url.clone(),
                    ..bookclerk_library::ListingDetail::default()
                },
                asin: c.asin.clone(),
                isbn: c.isbn.clone(),
                offers: Vec::new(),
                observed_at: now,
            },
            seed_scope: SeedScope::Own,
            origin: c.origin.clone(),
            seed_title: c.seed_title.clone(),
            seed_categories: c.seed_categories.clone(),
            starter_genre: c.starter_genre.clone(),
            fetched_at: now,
        }
    }

    /// A feed with one shelf of `items`.
    fn feed(items: Vec<Recommendation>) -> DiscoverFeed {
        DiscoverFeed {
            shelves: vec![DiscoverShelf {
                total: items.len(),
                seeds: Vec::new(),
                id: "author:ada".into(),
                title: "More from Ada Author".into(),
                subtitle: None,
                items,
            }],
            ..Default::default()
        }
    }

    /// The feed shelves digest moves with a rank or a heading and not with
    /// the order shelves were read in.
    #[test]
    fn the_feed_shelves_digest_moves_with_ranks_and_shelf_order() {
        let shelf = |id: &str, ranks: &[(&str, u32)]| crate::shelves::FeedShelf {
            id: id.into(),
            title: format!("List {id}"),
            subtitle: Some("Chirp".into()),
            ranks: ranks
                .iter()
                .map(|(p, r)| (("chirp".to_string(), (*p).to_string()), *r))
                .collect(),
            work_ranks: std::collections::HashMap::new(),
        };
        let a = shelf("feed:chirp:a", &[("p1", 1), ("p2", 2)]);
        let b = shelf("feed:chirp:b", &[("p3", 1)]);
        let digest = feed_shelves_digest(&[a.clone(), b.clone()]);
        assert_ne!(
            feed_shelves_digest(&[b.clone(), a.clone()]),
            digest,
            "reordered shelves are shown in another order"
        );
        let reordered_ranks = crate::shelves::FeedShelf {
            ranks: {
                let mut entries: Vec<_> = a.ranks.iter().map(|(k, v)| (k.clone(), *v)).collect();
                entries.reverse();
                entries.into_iter().collect()
            },
            ..a.clone()
        };
        assert_eq!(
            feed_shelves_digest(&[reordered_ranks, b.clone()]),
            digest,
            "the rank map's own order does not matter"
        );
        let swapped = shelf("feed:chirp:a", &[("p1", 2), ("p2", 1)]);
        assert_ne!(feed_shelves_digest(&[swapped, b.clone()]), digest);
        let renamed = crate::shelves::FeedShelf {
            title: "Other".into(),
            ..a.clone()
        };
        assert_ne!(feed_shelves_digest(&[renamed, b]), digest);
        assert_ne!(feed_shelves_digest(&[a]), digest);
    }

    /// Cards round-trip through the stored form exactly, and the stored
    /// feed carries no description.
    #[test]
    fn a_stored_feed_reads_back_the_cards_it_was_given() {
        let long = "A long blurb. ".repeat(120);
        let a = candidate("audible", "B001", &long);
        let b = candidate("libro", "978001", "Short blurb.");
        let pool = CandidatePool::from_rows(&[row(&a), row(&b)]);
        let original = feed(vec![card_from(&a), card_from(&b)]);

        let mut stored = original.clone();
        let json = encode_stored_feed(&mut stored, &pool, None, 192 * 1024).unwrap();
        assert!(!json.contains("A long blurb"), "{json}");
        assert!(!json.contains("covers.example"), "{json}");
        assert!(!json.contains("null"), "{json}");
        assert!(json.contains("matches liked author"));

        let mut read = decode_stored_feed(&json).unwrap().feed;
        assert!(feed_needs_pool(&read));
        join_feed(&mut read, &pool);
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            serde_json::to_value(&original).unwrap()
        );
    }

    /// What the pool shows on the cards is recorded with the feed, reads
    /// the same from the stripped stored cards, and moves with a cover.
    #[test]
    fn the_stored_context_records_what_the_pool_shows() {
        let a = candidate("audible", "B001", "Blurb.");
        let pool = CandidatePool::from_rows(&[row(&a)]);
        let original = feed(vec![card_from(&a)]);
        let scored = ScoringContext::of(None, &Default::default());
        let mut stored = original.clone();
        let json = encode_stored_feed(&mut stored, &pool, Some(&scored), 192 * 1024).unwrap();
        let read = decode_stored_feed(&json).unwrap();
        let shown = shown_digest(&original, &pool);
        assert_eq!(read.scored.unwrap().shown.as_deref(), Some(shown.as_str()));
        assert_eq!(shown_digest(&read.feed, &pool), shown);

        let mut recovered = a.clone();
        recovered.cover_url = Some("https://covers.example/new.jpg".into());
        let moved = CandidatePool::from_rows(&[row(&recovered)]);
        assert_ne!(shown_digest(&read.feed, &moved), shown);
    }

    /// The candidates digest moves with a field no card shows, a deleted
    /// row and one edition's offer aging out, and not with a row of another
    /// scope.
    #[test]
    fn the_candidates_digest_moves_with_every_row_read() {
        let now = chrono::Utc::now();
        let a = candidate("audible", "B001", "Blurb.");
        let b = candidate("libro", "978001", "Other.");
        let both = [row(&a), row(&b)];
        let digest = candidates_digest(&both, SeedScope::Own, now);
        let mut reordered = both.clone();
        reordered.reverse();
        assert_ne!(
            candidates_digest(&reordered, SeedScope::Own, now),
            digest,
            "the order rows merge in is input"
        );
        let mut moved = both.clone();
        moved[1].listing.detail.series = Some("Saga".into());
        assert_ne!(candidates_digest(&moved, SeedScope::Own, now), digest);
        assert_ne!(candidates_digest(&both[..1], SeedScope::Own, now), digest);
        let mut other = both.to_vec();
        other.push(row(&candidate("chirp", "C1", "Third.")));
        other[2].seed_scope = SeedScope::Household;
        assert_eq!(candidates_digest(&other, SeedScope::Own, now), digest);

        // Two priced editions: the older offer ages out while the other
        // stays fresh, and the digest moves with it.
        let offer = |age_hours: i64| bookclerk_library::ListingOffer {
            audience: bookclerk_library::OfferAudience::NonMember,
            price_cents: Some(1999),
            price_label: None,
            currency: Some("USD".into()),
            terms: bookclerk_library::OfferTerms::default(),
            observed_at: now - chrono::Duration::hours(age_hours),
        };
        let mut priced = both.clone();
        priced[0].listing.offers = vec![offer(23)];
        priced[1].listing.offers = vec![offer(1)];
        let fresh = candidates_digest(&priced, SeedScope::Own, now);
        assert_eq!(
            candidates_digest(&priced, SeedScope::Own, now + chrono::Duration::minutes(30)),
            fresh,
            "no offer aged out yet"
        );
        assert_ne!(
            candidates_digest(&priced, SeedScope::Own, now + chrono::Duration::hours(2)),
            fresh,
            "the first edition's offer aged out"
        );
    }

    /// The queue digest moves with any field of a wished work.
    #[test]
    fn the_queue_digest_moves_with_the_queue() {
        let entry = |subtitle: &str| -> bookclerk_library::GlobalQueueEntry {
            serde_json::from_value(serde_json::json!({
                "work_key": "k",
                "work_id": "w1",
                "title": "Wished",
                "subtitle": subtitle,
                "store_editions": [],
                "purchase_hints": [],
                "wish_count": 1,
                "wishers": [],
                "sample_uuids": [],
                "first_requested_at": "2026-12-01T00:00:00Z",
                "last_requested_at": "2026-12-01T00:00:00Z",
            }))
            .unwrap()
        };
        let digest = queue_digest(&[entry("One")]);
        assert_eq!(queue_digest(&[entry("One")]), digest);
        assert_ne!(queue_digest(&[entry("Two")]), digest);
        assert_ne!(queue_digest(&[]), digest);
    }

    /// Deleting the pooled row behind a card moves the digest even when the
    /// row showed no pooled field at all.
    #[test]
    fn a_deleted_row_moves_what_the_pool_shows() {
        let bare: StorefrontCandidate = serde_json::from_value(serde_json::json!({
            "source": "audible",
            "product_id": "B009",
            "title": "Bare",
            "origin": "related",
        }))
        .unwrap();
        let shown = feed(vec![card_from(&bare)]);
        let held = shown_digest(&shown, &CandidatePool::from_rows(&[row(&bare)]));
        let gone = shown_digest(&shown, &CandidatePool::from_rows(&[]));
        assert_ne!(held, gone);
    }

    /// A field whose card value differs from the pool's, such as metadata
    /// merged in from another store, stays in the stored card.
    #[test]
    fn a_field_the_pool_does_not_give_back_is_kept() {
        let a = candidate("audible", "B001", "Pool blurb.");
        let pool = CandidatePool::from_rows(&[row(&a)]);
        let mut card = card_from(&a);
        card.description = Some("Merged blurb from another store.".into());
        let mut stored = feed(vec![card.clone()]);
        let json = encode_stored_feed(&mut stored, &pool, None, 192 * 1024).unwrap();
        assert!(json.contains("Merged blurb"));
        let mut read = decode_stored_feed(&json).unwrap().feed;
        join_feed(&mut read, &pool);
        assert_eq!(
            read.shelves[0].items[0].description, card.description,
            "the stored value wins"
        );
    }

    /// A card's work comes from the first of its editions whose pooled
    /// listing has one, and branch availability is never stored.
    #[test]
    fn a_card_finds_its_work_through_the_pool_and_stores_no_availability() {
        let a = candidate("audible", "B001", "Blurb.");
        let b = candidate("libro", "978001", "Other blurb.");
        let mut no_work = row(&a);
        no_work.listing.work_id = None;
        let mut with_work = row(&b);
        with_work.listing.work_id = Some("w-libro".into());
        let pool = CandidatePool::from_rows(&[no_work, with_work]);
        let mut card = card_from(&a);
        assert_eq!(pool.work_for(&card), None);
        card.store_editions
            .push(StoreEdition::new("libro", "978001"));
        assert_eq!(pool.work_for(&card), Some("w-libro"));

        card.available_through = vec![crate::availability::BranchAvailability {
            work_id: "w-libro".into(),
            node_id: "node-b".into(),
            owner_name: Some("Riley".into()),
            store: "audible".into(),
            product_id: "B001".into(),
        }];
        let mut stored = feed(vec![card]);
        let json = encode_stored_feed(&mut stored, &pool, None, 192 * 1024).unwrap();
        assert!(!json.contains("node-b"), "{json}");
        assert!(!json.contains("available_through"), "{json}");
    }

    /// Another store edition's row fills a field the card's own row lacks.
    #[test]
    fn another_edition_fills_what_the_first_lacks() {
        let mut a = candidate("audible", "B001", "Blurb.");
        a.publisher = None;
        let b = candidate("libro", "978001", "Other blurb.");
        let pool = CandidatePool::from_rows(&[row(&a), row(&b)]);
        let mut card = card_from(&a);
        card.publisher.clone_from(&b.publisher);
        card.store_editions
            .push(StoreEdition::new("libro", "978001"));
        let original = feed(vec![card]);
        let mut stored = original.clone();
        let json = encode_stored_feed(&mut stored, &pool, None, 192 * 1024).unwrap();
        assert!(!json.contains("Pub House"), "{json}");
        let mut read = decode_stored_feed(&json).unwrap().feed;
        join_feed(&mut read, &pool);
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            serde_json::to_value(&original).unwrap()
        );
    }

    /// A card with no pool row (a wish, or a row replaced since) keeps its
    /// metadata in the stored feed, and a card whose row is gone at read
    /// time still shows its title.
    #[test]
    fn cards_without_a_pool_row_keep_or_lose_only_metadata() {
        let a = candidate("audible", "B001", "Blurb.");
        let mut wish = card_from(&candidate("chirp", "c-9", "Wished blurb."));
        wish.from_request = true;
        let pool = CandidatePool::from_rows(&[row(&a)]);
        let mut stored = feed(vec![card_from(&a), wish]);
        let json = encode_stored_feed(&mut stored, &pool, None, 192 * 1024).unwrap();
        assert!(json.contains("Wished blurb."));

        let mut read = decode_stored_feed(&json).unwrap().feed;
        join_feed(&mut read, &CandidatePool::default());
        let first = &read.shelves[0].items[0];
        assert_eq!(first.title, "Title B001");
        assert!(first.description.is_none());
        assert_eq!(
            read.shelves[0].items[1].description.as_deref(),
            Some("Wished blurb.")
        );
    }

    /// A title on two shelves is stored once and read back on both, and a
    /// damaged card index reads as a missing feed.
    #[test]
    fn a_title_on_two_shelves_is_stored_once() {
        let a = candidate("audible", "B001", "Blurb.");
        let b = candidate("libro", "978001", "Other blurb.");
        let pool = CandidatePool::from_rows(&[row(&a), row(&b)]);
        let mut both = feed(vec![card_from(&a), card_from(&b)]);
        let mut second = both.shelves[0].clone();
        second.id = "from_audible".into();
        second.items = vec![card_from(&b), card_from(&a)];
        second.total = 2;
        both.shelves.push(second);

        let json = encode_stored_feed(&mut both, &pool, None, 192 * 1024).unwrap();
        let envelope: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(
            envelope["cards"].as_array().map(Vec::len),
            Some(2),
            "{json}"
        );
        let read = decode_stored_feed(&json).unwrap().feed;
        let products = |at: usize| -> Vec<Option<String>> {
            read.shelves[at]
                .items
                .iter()
                .map(|r| r.candidate_product_id.clone())
                .collect()
        };
        assert_eq!(products(0), [Some("B001".into()), Some("978001".into())]);
        assert_eq!(products(1), [Some("978001".into()), Some("B001".into())]);
        assert_eq!(read.shelves[1].total, 2);

        let damaged = json.replacen("\"refs\":[0", "\"refs\":[9", 1);
        assert_ne!(damaged, json);
        assert!(decode_stored_feed(&damaged).is_none());
    }

    /// A feed in another format, or the full cards an older release stored,
    /// does not decode.
    #[test]
    fn other_formats_do_not_decode() {
        let old = serde_json::to_string(&feed(Vec::new())).unwrap();
        assert!(decode_stored_feed(&old).is_none());
        let newer =
            serde_json::json!({ "format": STORED_FEED_FORMAT + 1, "feed": feed(Vec::new()) });
        assert!(decode_stored_feed(&newer.to_string()).is_none());
        assert!(decode_stored_feed("not json").is_none());
        let current = serde_json::json!({ "format": STORED_FEED_FORMAT, "feed": feed(Vec::new()) });
        assert!(decode_stored_feed(&current.to_string()).is_some());
    }

    /// A pool with no rows is empty, and a card with nothing left out
    /// needs no pool.
    #[test]
    fn an_empty_pool_is_empty() {
        let pool = CandidatePool::from_rows(&[]);
        assert!(pool.by_edition.is_empty());
        assert!(!feed_needs_pool(&feed(vec![Recommendation::default()])));
    }

    /// The measured demo feed (eleven shelves, 15 cards on a full one, half
    /// the cards with a 1,600-character description) was over the 192 KiB
    /// stored budget as full cards. Stored as references it is a fraction
    /// of that, and keeps every card and reason.
    #[test]
    fn the_measured_demo_feed_fits_with_every_card() {
        let blurb = "Blurb text. ".repeat(137);
        let lens = [15, 15, 15, 15, 4, 15, 15, 15, 3, 15, 4];
        let mut rows = Vec::new();
        let mut original = DiscoverFeed::default();
        for (n, len) in lens.into_iter().enumerate() {
            let mut items = Vec::new();
            for i in 0..len {
                let mut c = candidate("audible", &format!("B{n:02}{i:02}"), &blurb);
                if i % 2 == 1 {
                    c.description = None;
                }
                c.categories = Some("Science Fiction & Fantasy, Epic, Adventure, ".repeat(6));
                let mut card = card_from(&c);
                card.reasons = (0..5)
                    .map(|r| format!("reason {r} for this card, words"))
                    .collect();
                card.seed_categories = Some("Fiction, Fantasy, Epic".into());
                rows.push(row(&c));
                items.push(card);
            }
            original.shelves.push(DiscoverShelf {
                total: items.len(),
                seeds: Vec::new(),
                id: format!("shelf{n}"),
                title: format!("Shelf {n}"),
                subtitle: None,
                items,
            });
        }
        let full = serde_json::to_string(&serde_json::to_string(&original).unwrap())
            .unwrap()
            .len();
        assert!(full > 192 * 1024, "fixture is only {full} bytes");

        let pool = CandidatePool::from_rows(&rows);
        let mut stored = original.clone();
        let json = encode_stored_feed(&mut stored, &pool, None, 192 * 1024).unwrap();
        let bytes = serde_json::to_string(&json).unwrap().len();
        assert!(bytes < 96 * 1024, "stored feed is {bytes} bytes");
        let mut read = decode_stored_feed(&json).unwrap().feed;
        join_feed(&mut read, &pool);
        assert_eq!(
            serde_json::to_value(&read).unwrap(),
            serde_json::to_value(&original).unwrap()
        );
    }
}
