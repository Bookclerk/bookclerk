//! Suggest storefronts where a title might be purchased (with live pricing).

use bookclerk_config::task::JoinSetExt as _;
use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

use bookclerk_enrich::{normalize_region, region_tld};
use bookclerk_library::ListedProduct;
use bookclerk_source::{
    PriceLookup, PricedAnswer, PurchaseHintOpts, SourcePurchaseHint, SourceRegistry,
};

use crate::error::Result;
use crate::identity::works_match;
use crate::stored_prices::{offers_of_hint, StoredCard, StoredPrices};

/// A purchase / catalog availability hint (optionally priced at view time).
#[derive(
    Debug, Clone, Default, serde::Serialize, serde::Deserialize, PartialEq, Eq, utoipa::ToSchema,
)]
pub struct PurchaseHint {
    /// Canonical storefront / plugin id (`audible`, `libro`, `chirp`, …).
    #[schema(example = "libro")]
    pub source: String,
    /// Storefront-native product id (ASIN, ISBN, UUID, …).
    #[schema(example = "9780441478125")]
    pub product_id: String,
    /// Display title as shown on the storefront or library card.
    #[schema(example = "The Left Hand of Darkness")]
    pub title: Option<String>,
    /// Absolute HTTPS URL.
    #[schema(example = "https://libro.fm/audiobooks/9780441478125")]
    pub url: Option<String>,
    /// Primary / best known sell price in minor units (prefer member when dual).
    /// `0` = free.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 1499)]
    pub price_cents: Option<i64>,
    /// ISO 4217 currency code for price fields (`USD`, `EUR`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "USD")]
    pub currency: Option<String>,
    /// Display string from the store (`$2.99`, `FREE`, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "$14.99")]
    pub price_label: Option<String>,
    /// Non-member / list price in integer cents when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 2999)]
    pub list_price_cents: Option<i64>,
    /// Human-readable list price from the storefront.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "$29.99")]
    pub list_price_label: Option<String>,
    /// Member / credit price in integer cents when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 1499)]
    pub member_price_cents: Option<i64>,
    /// Human-readable member price from the storefront.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "$14.99")]
    pub member_price_label: Option<String>,
    /// While a sale open to everyone runs, the usual price it lowers, in
    /// minor units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 2999)]
    pub regular_price_cents: Option<i64>,
    /// The store's text for the usual price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "$29.99")]
    pub regular_price_label: Option<String>,
    /// When the sale ends, when the store says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "2027-01-02T23:59:59Z")]
    pub sale_ends_at: Option<chrono::DateTime<chrono::Utc>>,
    /// What the title costs in the store's credits, when it states that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = 1)]
    pub credit_price: Option<i64>,
    /// Whether the store sells the title for credits. Omitted when it does
    /// not say, or has no credits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = true)]
    pub credits_accepted: Option<bool>,
    /// When the store quoted these prices.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-12-27T17:30:00Z")]
    pub priced_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl PurchaseHint {
    /// URL-only catalog link (no price yet).
    ///
    /// # Arguments
    ///
    /// * `source` - Storefront id or filesystem source path, depending on call site.
    /// * `product_id` - Storefront-native product id.
    /// * `title` - Display title.
    /// * `url` - Absolute URL being checked or opened.
    ///
    /// # Returns
    ///
    /// Updated `Self` for chaining.
    #[must_use]
    pub fn link(
        source: impl Into<String>,
        product_id: impl Into<String>,
        title: Option<String>,
        url: Option<String>,
    ) -> Self {
        Self {
            source: source.into(),
            product_id: product_id.into(),
            title,
            url,
            ..Self::default()
        }
    }

    #[cfg(test)]
    fn with_price(mut self, cents: i64, currency: &str, label: impl Into<String>) -> Self {
        self.price_cents = Some(cents.max(0));
        self.currency = Some(currency.to_string());
        self.price_label = Some(label.into());
        self
    }

    #[cfg(test)]
    fn with_dual_price(
        mut self,
        member_cents: i64,
        list_cents: i64,
        currency: &str,
        member_label: impl Into<String>,
        list_label: impl Into<String>,
    ) -> Self {
        let member_label = member_label.into();
        let list_label = list_label.into();
        self.currency = Some(currency.to_string());
        self.member_price_cents = Some(member_cents.max(0));
        self.member_price_label = Some(member_label.clone());
        self.list_price_cents = Some(list_cents.max(0));
        self.list_price_label = Some(list_label);
        // Primary / “best known” mirrors store dual-price helpers (member first).
        self.price_cents = Some(member_cents.max(0));
        self.price_label = Some(member_label);
        self
    }

    /// Maps a storefront [`SourcePurchaseHint`] onto a discover [`PurchaseHint`], decoding HTML entities.
    fn from_source_hint(source: &str, hint: SourcePurchaseHint) -> Self {
        let hint = hint.decode_html_entities();
        let priced = hint.price_cents.is_some() || hint.price_label.is_some();
        let mut out = Self {
            source: source.to_string(),
            product_id: hint.product_id,
            title: hint.title,
            url: hint.url,
            price_cents: hint.price_cents,
            currency: hint.currency,
            price_label: hint.price_label,
            list_price_cents: hint.list_price_cents,
            list_price_label: hint.list_price_label,
            member_price_cents: hint.member_price_cents,
            member_price_label: hint.member_price_label,
            priced_at: priced.then(chrono::Utc::now),
            ..Self::default()
        };
        out.set_terms(&hint.terms);
        out
    }
}

/// Inputs for view-time catalog + pricing lookup.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct PurchaseHintsQuery {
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
    /// Storefront id of the edition that produced this card.
    #[schema(example = "libro")]
    pub candidate_source: Option<String>,
    /// Storefront product id of the edition that produced this card.
    #[schema(example = "9780441478125")]
    pub candidate_product_id: Option<String>,
    /// Known storefront editions already on the recommendation card.
    #[serde(default)]
    pub store_editions: Vec<crate::identity::StoreEdition>,
    /// Marketplace / region code (`us`, `uk`, …) for catalog lookups.
    #[schema(example = "us")]
    pub region: Option<String>,
    /// Storefronts the caller has linked accounts for. Treated as **member**
    /// pricing when picking `best`; other stores are compared at list /
    /// non-member price. Every catalog match is still returned in `hints`.
    #[serde(default)]
    #[schema(example = json!(["libro"]))]
    pub preferred_sources: Vec<String>,
}

/// Priced catalog matches for one title, sorted best-first.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize, utoipa::ToSchema)]
pub struct PurchaseHintsResponse {
    /// Resolved purchase hints for this query.
    pub hints: Vec<PurchaseHint>,
    /// Lowest-priced hint (or first catalog hit when no prices resolved).
    pub best: Option<PurchaseHint>,
    /// Stores among `hints` the caller has an account at, in lower case: a
    /// member price is theirs only there, and elsewhere the list price is.
    /// Omitted when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(example = json!(["libro"]))]
    pub member_stores: Vec<String>,
    /// True when a store in `unanswered` has not answered yet, or when the
    /// hints could not be checked against the card's recording in time: the
    /// hints here are good to show, but a cheaper one may be missing, so a
    /// client asks again shortly, which asks only the stores still missing.
    /// Until then any hint here may name another recording of the book, since
    /// the check may be what did not finish, also with stores in `unanswered`.
    /// Omitted (false) for a finished lookup.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[schema(example = false)]
    pub incomplete: bool,
    /// The ids of the stores that have not answered for this title: out of
    /// time, failing, or paused after asking to slow down. A store that
    /// answered without a hint does not sell the title and is not named.
    /// Omitted when every store answered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schema(example = json!(["chirp"]))]
    pub unanswered: Vec<String>,
}

/// Look up purchase links via registered
/// [`bookclerk_source::ContentSource::purchase_hint`] (no prices).
///
/// Call [`resolve_purchase_hints`] for multi-store + live pricing.
///
/// # Arguments
///
/// * `registry` - Configured content-source or integration registry.
/// * `title` - Display title.
/// * `author` - String `author` for this call.
/// * `asin` - Optional Audible / Amazon ASIN.
/// * `isbn` - Optional ISBN (any punctuation; normalized internally).
/// * `region` - Marketplace / region code (`us`, `uk`, …).
///
/// # Returns
///
/// On success, the inner `Vec<PurchaseHint>` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn purchase_hints_for(
    registry: &SourceRegistry,
    title: &str,
    author: Option<&str>,
    asin: Option<&str>,
    isbn: Option<&str>,
    region: &str,
) -> Result<Vec<PurchaseHint>> {
    let mut hints = Vec::new();
    let region = normalize_region(region);

    let opts = PurchaseHintOpts {
        product_id: None,
        title: Some(title.to_string()).filter(|s| !s.trim().is_empty()),
        authors: author.map(str::to_string),
        asin: asin.map(str::to_string),
        isbn: isbn.map(str::to_string),
        region,
        with_price: false,
        lookup: PriceLookup::Unspecified,
    };
    append_registry_hints(registry, &mut hints, &opts, None).await;

    Ok(hints)
}

/// Seed a deterministic storefront URL from a known candidate (no remote I/O).
///
/// # Arguments
///
/// * `source` - Storefront id or filesystem source path, depending on call site.
/// * `product_id` - Storefront-native product id.
/// * `title` - Display title.
/// * `region` - Marketplace / region code (`us`, `uk`, …).
///
/// # Returns
///
/// `Some(...)` when found / applicable; otherwise `None`.
#[must_use]
pub fn seed_purchase_hint(
    source: &str,
    product_id: &str,
    title: Option<String>,
    region: &str,
) -> Option<PurchaseHint> {
    let pid = product_id.trim();
    if pid.is_empty() {
        return None;
    }
    let region = normalize_region(region);
    match source.trim().to_ascii_lowercase().as_str() {
        "audible" => Some(audible_hint(pid, title, &region)),
        "libro" => Some(libro_hint(pid, title)),
        "chirp" => Some(PurchaseHint::link(
            "chirp",
            pid,
            title,
            Some(format!("https://www.chirpbooks.com/audiobooks/{pid}")),
        )),
        "graphicaudio" => Some(PurchaseHint::link(
            "graphicaudio",
            pid,
            title,
            Some(format!(
                "https://www.graphicaudio.net/catalog/product/view/id/{pid}"
            )),
        )),
        _ => None,
    }
}

/// How long a store's answer about one card is kept.
const STORE_ANSWER_TTL: Duration = Duration::from_secs(10 * 60);

/// Most store answers kept at once: a few pages of cards at a handful of
/// stores each.
const STORE_ANSWERS_KEPT: usize = 2_048;

/// The hints each store gave for each card a moment ago, by
/// [`store_answer_key`]. An empty list is a store that does not sell the
/// title; a store that did not answer has no entry.
fn store_answer_cache() -> &'static crate::ttl_cache::TtlCache<Vec<PurchaseHint>> {
    static CACHE: std::sync::OnceLock<crate::ttl_cache::TtlCache<Vec<PurchaseHint>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| crate::ttl_cache::TtlCache::new(STORE_ANSWER_TTL, STORE_ANSWERS_KEPT))
}

/// The kept answer of [`store_answer_cache`] under `key`, unless a sale in it
/// has ended since the store gave it.
fn kept_answer(key: &str) -> Option<Vec<PurchaseHint>> {
    let now = chrono::Utc::now();
    store_answer_cache()
        .get(key)
        .filter(|hints| !hints.iter().any(|hint| hint.sale_ended_since(now)))
}

/// Which of a plugin's deployed instances a store is: its instance id, else
/// its plugin key. Two instances share a store id but answer on their own.
fn instance_of(store: &dyn bookclerk_source::ContentSource) -> &str {
    store
        .plugin_instance_id()
        .unwrap_or_else(|| store.plugin_key())
}

/// A store's id and instance, which name it within a batch.
fn store_of(store: &dyn bookclerk_source::ContentSource) -> (String, String) {
    (store.id().to_string(), instance_of(store).to_string())
}

/// Cache key of one store's answer about one card: the store and everything
/// about the card its answer depends on. The caller's own stores are not
/// part of it, since they only choose between the hints.
fn store_answer_key(
    store: &dyn bookclerk_source::ContentSource,
    query: &PurchaseHintsQuery,
    region: &str,
) -> String {
    let mut editions: Vec<_> = query
        .store_editions
        .iter()
        .map(|e| format!("{}:{}", e.source.to_ascii_lowercase(), e.product_id))
        .collect();
    editions.sort();
    crate::ttl_cache::cache_key(&[
        "purchase-hints",
        store.id(),
        instance_of(store),
        region,
        query.title.as_str(),
        query.authors.as_deref().unwrap_or(""),
        query.asin.as_deref().unwrap_or(""),
        query.isbn.as_deref().unwrap_or(""),
        query.candidate_source.as_deref().unwrap_or(""),
        query.candidate_product_id.as_deref().unwrap_or(""),
        &editions.join(","),
    ])
}

/// [`store_answer_key`] of a watched book. What a store's search results come
/// to for one that names no product there also depends on the `work` they are
/// compared with, so its answers are kept apart from every other card's.
fn watched_answer_key(
    store: &dyn bookclerk_source::ContentSource,
    query: &PurchaseHintsQuery,
    region: &str,
    work: Option<&WatchedWork>,
) -> String {
    let key = store_answer_key(store, query, region);
    match work.filter(|_| product_at(query, store.id()).is_none()) {
        Some(WatchedWork {
            work_id,
            edition_id,
        }) => crate::ttl_cache::cache_key(&[
            "watched",
            &key,
            work_id,
            edition_id.as_deref().unwrap_or(""),
        ]),
        None => key,
    }
}

/// Resolve every catalog match and attach live prices (view-time).
///
/// One query through [`resolve_purchase_hints_batch`], so a single card
/// is priced the same way as a page of them: the same lookups, the same
/// evaluation of title-search records, and the same cache.
///
/// # Arguments
///
/// * `registry` - Configured content-source or integration registry.
/// * `library` - The library whose listing pool places title-search
///   records; `None` keeps only records that carry the card's ISBN or ASIN.
/// * `query` - The card to price.
/// * `wait` - How long to wait for the slower stores.
///
/// # Returns
///
/// On success, the inner `PurchaseHintsResponse` value.
///
/// # Errors
///
/// Returns an error when the underlying I/O, parse, network, or store operation fails.
pub async fn resolve_purchase_hints(
    registry: &SourceRegistry,
    library: Option<&bookclerk_library::LibraryStore>,
    query: &PurchaseHintsQuery,
    wait: StoreWait,
) -> Result<PurchaseHintsResponse> {
    resolve_purchase_hints_batch(registry, library, std::slice::from_ref(query), wait)
        .await
        .into_iter()
        .next()
        .unwrap_or_else(|| Ok(PurchaseHintsResponse::default()))
}

/// Drops live purchase hints that sell another recording than the card's.
///
/// A store answers a price lookup by searching its catalog, and the host can
/// only check the answer's title, so a store whose first hit is another
/// recording of the book (a full-cast dramatisation for a narration) would
/// price the card with it. The shared listing pool knows which expression
/// (recording) each listed product is: when it knows the card's own
/// editions, a hint whose product the pool placed only in other expressions
/// is dropped, and `best` is picked again. A hint for a product the pool
/// never listed stays, as does every hint when the pool knows none of the
/// card's editions.
///
/// # Arguments
///
/// * `library` - The library whose listing pool is read.
/// * `registry` - Storefronts, to name each hint's store by its PluginKey.
/// * `query` - The card's lookup: its candidate edition and store editions.
/// * `response` - The resolved hints, filtered in place.
///
/// # Errors
///
/// Returns the library read error.
pub async fn retain_card_recording(
    library: &bookclerk_library::LibraryStore,
    registry: &SourceRegistry,
    query: &PurchaseHintsQuery,
    response: &mut PurchaseHintsResponse,
) -> Result<()> {
    retain_card_recordings(
        library,
        registry,
        std::slice::from_ref(query),
        std::slice::from_mut(response),
    )
    .await
}

/// [`retain_card_recording`] for a batch of cards, with one pool read.
///
/// A batch route checks every card's hints at once: the pool is read once
/// for all the cards' editions and hints together, instead of once per card
/// one after another.
///
/// # Arguments
///
/// * `library` - The library whose listing pool is read.
/// * `registry` - Storefronts, to name each hint's store by its PluginKey.
/// * `queries` - The cards' lookups, in batch order.
/// * `responses` - Their resolved hints, in the same order, filtered in
///   place; a response without a query (or a query without a response) is
///   left alone.
///
/// # Errors
///
/// Returns the library read error; no response is changed then.
pub async fn retain_card_recordings(
    library: &bookclerk_library::LibraryStore,
    registry: &SourceRegistry,
    queries: &[PurchaseHintsQuery],
    responses: &mut [PurchaseHintsResponse],
) -> Result<()> {
    let key_of = |source: &str| -> Option<String> {
        registry.get(source).map(|s| s.plugin_key().to_string())
    };
    // The card and its hints are both in the card's marketplace: a store
    // was asked about it there.
    let markets: Vec<String> = queries.iter().map(query_region).collect();
    let cards: Vec<Vec<ListedProduct>> = queries
        .iter()
        .zip(&markets)
        .map(|(query, market)| {
            card_editions(query)
                .into_iter()
                .filter_map(|(source, product)| {
                    Some(ListedProduct::new(
                        key_of(&source)?,
                        market.clone(),
                        product,
                    ))
                })
                .collect()
        })
        .collect();
    let hints: Vec<Vec<Option<ListedProduct>>> = responses
        .iter()
        .zip(markets.iter().chain(std::iter::repeat(&String::new())))
        .map(|(response, market)| {
            response
                .hints
                .iter()
                .map(|h| {
                    Some(ListedProduct::new(
                        key_of(&h.source)?,
                        market.clone(),
                        h.product_id.clone(),
                    ))
                })
                .collect()
        })
        .collect();
    let mut pairs: Vec<ListedProduct> = Vec::new();
    for (card, card_hints) in cards.iter().zip(&hints) {
        if card.is_empty() {
            continue;
        }
        pairs.extend(card.iter().cloned());
        pairs.extend(card_hints.iter().flatten().cloned());
    }
    if pairs.is_empty() {
        return Ok(());
    }
    pairs.sort();
    pairs.dedup();
    let expressions = library.listing_expressions(&pairs).await?;
    for ((query, card), (response, card_hints)) in queries
        .iter()
        .zip(&cards)
        .zip(responses.iter_mut().zip(&hints))
    {
        let card_expressions: std::collections::BTreeSet<&String> = card
            .iter()
            .filter_map(|pair| expressions.get(pair))
            .flatten()
            .collect();
        if card_expressions.is_empty() {
            continue;
        }
        let keep: Vec<bool> = card_hints
            .iter()
            .map(|pair| {
                pair.as_ref()
                    .and_then(|pair| expressions.get(pair))
                    .is_none_or(|own| own.iter().any(|x| card_expressions.contains(x)))
            })
            .collect();
        if keep.iter().all(|k| *k) {
            continue;
        }
        let mut kept = keep.into_iter();
        response.hints.retain(|hint| {
            let keep = kept.next().unwrap_or(true);
            if !keep {
                tracing::debug!(
                    source = %hint.source,
                    product_id = %hint.product_id,
                    "dropping purchase hint for another recording than the card's"
                );
            }
            keep
        });
        let preferred = preferred_source_set(&query.preferred_sources);
        response.best = best_purchase_hint_preferring(&response.hints, &preferred)
            .map(|h| best_hint_for_caller(h, &preferred));
        response.member_stores = member_stores(&response.hints, &preferred);
    }
    Ok(())
}

/// The marketplace a card is priced in: its region, normalized (`us`
/// when it names none), as [`resolve_purchase_hints_batch`] asks the stores.
pub(crate) fn query_region(query: &PurchaseHintsQuery) -> String {
    normalize_region(query.region.as_deref().unwrap_or("us"))
}

/// The card's own store editions, as `(source, product_id)`: its candidate
/// edition first, then its other store editions, without repeats. A card
/// that names no store edition but an ASIN is that Audible product.
fn card_editions(query: &PurchaseHintsQuery) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut push = |source: &str, product: &str| {
        let (source, product) = (source.trim(), product.trim());
        if source.is_empty() || product.is_empty() {
            return;
        }
        if !out
            .iter()
            .any(|(s, p)| s.eq_ignore_ascii_case(source) && p == product)
        {
            out.push((source.to_string(), product.to_string()));
        }
    };
    if let (Some(source), Some(product)) = (
        query.candidate_source.as_deref(),
        query.candidate_product_id.as_deref(),
    ) {
        push(source, product);
    }
    for edition in &query.store_editions {
        push(&edition.source, &edition.product_id);
    }
    // A card named only by its ASIN is that Audible product.
    let named = query.candidate_product_id.is_some() || !query.store_editions.is_empty();
    if !named {
        if let Some(asin) = query.asin.as_deref() {
            push("audible", asin);
        }
    }
    out
}

/// Pick the lowest-priced hint (ties keep earlier order). Unpriced sort after priced.
///
/// # Arguments
///
/// * `hints` - Purchase hints to pick from.
///
/// # Returns
///
/// `Some(...)` when found / applicable; otherwise `None`.
#[must_use]
pub fn best_purchase_hint(hints: &[PurchaseHint]) -> Option<&PurchaseHint> {
    hints.iter().min_by(|a, b| cmp_hint_price(a, b))
}

/// Pick the offer the caller would actually pay least for.
///
/// Linked storefronts (`preferred`) are compared at **member** price; every
/// other store is compared at **list / non-member** price. That way a Libro-only
/// member still sees Audible on the shelf when Audible’s non-member price beats
/// Libro’s member price. When nothing is linked, all stores are compared as
/// non-members. Hints with no usable price for that role sort last.
///
/// # Arguments
///
/// * `hints` - Purchase hints to pick from.
/// * `preferred` - String `preferred` for this call.
///
/// # Returns
///
/// `Some(...)` when found / applicable; otherwise `None`.
#[must_use]
pub fn best_purchase_hint_preferring<'a>(
    hints: &'a [PurchaseHint],
    preferred: &std::collections::HashSet<String>,
) -> Option<&'a PurchaseHint> {
    hints.iter().min_by(|a, b| {
        let a_pref = source_is_preferred(&a.source, preferred);
        let b_pref = source_is_preferred(&b.source, preferred);
        match (
            effective_price_cents(a, a_pref),
            effective_price_cents(b, b_pref),
        ) {
            (Some(x), Some(y)) => x.cmp(&y),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
    })
}

/// True when the caller has a linked account for this storefront (member pricing).
pub(crate) fn source_is_preferred(
    source: &str,
    preferred: &std::collections::HashSet<String>,
) -> bool {
    !preferred.is_empty() && preferred.contains(&source.to_ascii_lowercase())
}

/// The stores of `hints` the caller has an account at, each once, in lower
/// case and in alphabetical order.
fn member_stores(
    hints: &[PurchaseHint],
    preferred: &std::collections::HashSet<String>,
) -> Vec<String> {
    let stores: std::collections::BTreeSet<String> = hints
        .iter()
        .filter(|hint| source_is_preferred(&hint.source, preferred))
        .map(|hint| hint.source.to_ascii_lowercase())
        .collect();
    stores.into_iter().collect()
}

/// Price used when ranking `best` for a caller.
///
/// - Linked (member): member → primary → list
/// - Unlinked / no accounts: list → primary (when not a dual member-only primary) → member
pub(crate) fn effective_price_cents(hint: &PurchaseHint, as_member: bool) -> Option<i64> {
    if as_member {
        return hint
            .member_price_cents
            .or(hint.price_cents)
            .or(hint.list_price_cents)
            .map(|c| c.max(0));
    }
    if let Some(list) = hint.list_price_cents {
        return Some(list.max(0));
    }
    // Single-price stores (Chirp, …): `price_cents` is what anyone pays.
    // Dual-price rows always set list when member is present (see store helpers).
    hint.price_cents
        .or(hint.member_price_cents)
        .map(|c| c.max(0))
}

/// Shape `best` so shelf/UI primary fields match what the caller would pay.
fn best_hint_for_caller(
    hint: &PurchaseHint,
    preferred: &std::collections::HashSet<String>,
) -> PurchaseHint {
    let as_member = source_is_preferred(&hint.source, preferred);
    let mut out = hint.clone();
    if as_member {
        if let Some(member) = out.member_price_cents {
            out.price_cents = Some(member);
            if let Some(label) = out.member_price_label.clone() {
                out.price_label = Some(label);
            }
        }
        return out;
    }
    // Non-member: surface list as primary and drop member so shelf formatters
    // do not prefer a coupon the caller cannot use.
    if let Some(list) = out.list_price_cents {
        out.price_cents = Some(list);
        out.price_label = out
            .list_price_label
            .clone()
            .or_else(|| out.price_label.clone());
        out.member_price_cents = None;
        out.member_price_label = None;
    }
    out
}

/// Longest a batch waits for its lookups before answering with what has
/// resolved. Under the daemon's 25 s route budget, so a slow store never
/// turns a page of cards into one failed request.
pub const BATCH_DEADLINE: Duration = Duration::from_secs(10);

/// How long a batch waits for every store once it has a price to show. Long
/// enough for a store that is merely not the first, short enough that a page
/// does not wait for the slowest one.
pub const FIRST_PRICES_WAIT: Duration = Duration::from_millis(2_500);

/// How long a price lookup waits for the slower stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreWait {
    /// Answer [`FIRST_PRICES_WAIT`] in when some store has answered, else
    /// as soon as one does. The others go on in the background, and what
    /// they say is kept for the next ask. For a page someone looks at,
    /// which asks again.
    FirstPrices,
    /// Wait for every store, up to [`BATCH_DEADLINE`]. For a caller that
    /// asks once.
    AllStores,
}

/// The lookups of [`store_answer_key`]s a store is working on now, each with
/// a channel that says `true` when the lookup is over, and closes without
/// it when the lookup was cancelled.
type LookupsUnderWay = std::sync::Mutex<HashMap<String, tokio::sync::watch::Receiver<bool>>>;

/// The process-wide [`LookupsUnderWay`], so a card asked about again while a
/// store is still on it waits for that answer instead of asking twice.
fn lookups_under_way() -> &'static LookupsUnderWay {
    static UNDER_WAY: std::sync::OnceLock<LookupsUnderWay> = std::sync::OnceLock::new();
    UNDER_WAY.get_or_init(LookupsUnderWay::default)
}

/// A card another lookup is already on, by index, with that lookup's channel.
type JoinedCard = (usize, tokio::sync::watch::Receiver<bool>);

/// Marks lookups as under way while it lives. Dropping it, also when the
/// lookup is cancelled or panics, ends the mark and wakes who waits.
struct UnderWay {
    /// The keys marked.
    keys: Vec<String>,
    /// Tells who waits that the lookup is over.
    done: tokio::sync::watch::Sender<bool>,
}

impl UnderWay {
    /// Splits a store's cards into the ones to ask about, now marked, and
    /// the ones another lookup is already on, with its channel.
    fn claim(cards: Vec<(usize, String)>) -> (Self, Vec<usize>, Vec<JoinedCard>) {
        let (done, waiting) = tokio::sync::watch::channel(false);
        let mut under_way = lookups_under_way()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (mut keys, mut asked, mut joined) = (Vec::new(), Vec::new(), Vec::new());
        for (i, key) in cards {
            match under_way.get(&key) {
                // A card listed twice in this batch joins its own lookup.
                Some(lookup) => joined.push((i, lookup.clone())),
                None => {
                    under_way.insert(key.clone(), waiting.clone());
                    keys.push(key);
                    asked.push(i);
                }
            }
        }
        drop(under_way);
        (Self { keys, done }, asked, joined)
    }

    /// Ends the mark of a lookup that ran to its end, whatever it found.
    fn finish(self) {
        self.done.send_replace(true);
    }
}

impl Drop for UnderWay {
    fn drop(&mut self) {
        let mut under_way = lookups_under_way()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for key in &self.keys {
            under_way.remove(key);
        }
    }
}

/// What a lookup found for one card.
struct CardAnswer {
    /// The store's id and instance.
    store: (String, String),
    /// The card's index in the batch.
    card: usize,
    /// The hints to show.
    hints: Vec<PurchaseHint>,
    /// Whether the store finished, so it need not be asked again.
    finished: bool,
    /// What the store said, when an offer was left out only because the pool
    /// did not hold the card yet. Such an answer is not kept.
    unplaced: Option<UnplacedAnswer>,
}

/// A store's answer whose records are in the pool while the card's own
/// edition is not, held until another store's records may have added it.
struct UnplacedAnswer {
    /// The store that answered.
    source: std::sync::Arc<dyn bookclerk_source::ContentSource>,
    /// The card's index in the batch.
    card: usize,
    /// What the store said about it.
    answer: PricedAnswer,
    /// [`Batch::additions`] as far as this answer's placement surely saw.
    seen: usize,
    /// [`Placement::unresolved`] of the placement that wrote its records.
    unresolved: bool,
}

/// Resolve many purchase-hint queries at once (order preserved).
///
/// What a store answered about a card is kept for a while, so each store is
/// asked only about the cards it has not answered yet, **once**, through
/// [`bookclerk_source::ContentSource::purchase_hint_answers`], for all of
/// them together: a store whose catalog prices many products per request
/// makes one request for a page of cards. A store gets [`BATCH_DEADLINE`]:
/// one still working then counts as timed out. `wait` says whether the
/// batch waits that long for it, or answers with the first prices and lets
/// it go on. A card a store is still working on is not asked about twice.
/// When the caller stops waiting for the batch, its lookups are cancelled.
///
/// A card some store has not answered (timed out, failed, paused, or not
/// looked up within the guest's own budget) carries what the other stores
/// said, names that store in `unanswered` and is `incomplete`: the page
/// shows the prices it has and asks again, which asks only those stores. A
/// store that asks to slow down
/// ([`bookclerk_source::SourceError::RateLimited`]) is left alone for the
/// time it said (see [`RATE_LIMIT_FIRST_PAUSE`]).
///
/// Each store is asked the strongest way it supports: by the product it
/// already sells, by the card's exact ISBN or ASIN when it declared that
/// lookup, else by title. A title search's records are
/// stored in the listing pool and kept only for the card's recording.
///
/// # Arguments
///
/// * `registry` - Configured content-source or integration registry.
/// * `library` - The library whose listing pool places title-search
///   records, keeping those of the card's recording; `None` keeps only
///   records that carry the card's ISBN or ASIN.
/// * `queries` - Batch of purchase-hint queries.
/// * `wait` - How long to wait for the slower stores.
///
/// # Returns
///
/// One result per query, in request order.
pub async fn resolve_purchase_hints_batch(
    registry: &SourceRegistry,
    library: Option<&bookclerk_library::LibraryStore>,
    queries: &[PurchaseHintsQuery],
    wait: StoreWait,
) -> Vec<Result<PurchaseHintsResponse>> {
    let started = tokio::time::Instant::now();
    let deadline = started + BATCH_DEADLINE;
    let regions: Vec<String> = queries.iter().map(query_region).collect();
    // Each query starts from its trusted seeds, then what each store
    // answered a moment ago.
    let mut hints: Vec<Vec<PurchaseHint>> = queries
        .iter()
        .zip(&regions)
        .map(|(q, region)| seeded_hints(q, region))
        .collect();
    // The stores that have not answered each query yet, by id and instance.
    let mut unanswered: Vec<BTreeSet<(String, String)>> = vec![BTreeSet::new(); queries.len()];
    // The answers whose records need a card the pool lacked.
    let mut unplaced: Vec<UnplacedAnswer> = Vec::new();
    // Whether there is a price to show without waiting on.
    let mut has_answer = false;
    let now = chrono::Utc::now();
    let stored = match library {
        Some(library) => stored_prices(registry, library, queries, &regions).await,
        None => StoredPrices::default(),
    };
    let fresh_for = crate::stored_prices::fresh_for(queries.len());
    // Stored prices old enough that the store is asked too: shown for the
    // stores that have not answered when the batch does.
    let mut aging: Vec<(usize, (String, String), PurchaseHint)> = Vec::new();

    let batch = std::sync::Arc::new(Batch {
        registry: registry.clone(),
        library: library.cloned(),
        queries: queries.to_vec(),
        regions,
        works: Vec::new(),
        deadline,
        additions: std::sync::atomic::AtomicUsize::new(0),
    });
    // The stores each card's caller has an account at.
    let members: Vec<_> = queries
        .iter()
        .map(|query| preferred_source_set(&query.preferred_sources))
        .collect();
    let mut set: tokio::task::JoinSet<Vec<CardAnswer>> = tokio::task::JoinSet::new();
    for source in registry.all() {
        let id = source.id().to_string();
        let store = store_of(source.as_ref());
        let mut missing: Vec<(usize, String)> = Vec::new();
        for (i, (query, region)) in queries.iter().zip(&batch.regions).enumerate() {
            let key = store_answer_key(source.as_ref(), query, region);
            match kept_answer(&key) {
                Some(kept) => {
                    has_answer |= !kept.is_empty();
                    for hint in kept {
                        merge_or_push(&mut hints[i], hint);
                    }
                }
                None => {
                    let as_member = source_is_preferred(&id, &members[i]);
                    let key_of_store = source.plugin_key();
                    let price = stored.price_of(i, &id, key_of_store, as_member, fresh_for, now);
                    has_answer |= price.is_some();
                    match price {
                        Some(price) if price.fresh => {
                            merge_or_push(&mut hints[i], price.hint);
                            continue;
                        }
                        Some(price) => aging.push((i, store.clone(), price.hint)),
                        None => {}
                    }
                    unanswered[i].insert(store.clone());
                    missing.push((i, key));
                }
            }
        }
        if missing.is_empty() {
            continue;
        }
        if store_breaker_open(&id, std::time::Instant::now()) {
            tracing::debug!(source = %id, "purchase_hints skipped: store paused");
            continue;
        }
        let (under_way, asked, joined) = UnderWay::claim(missing);
        if !joined.is_empty() {
            set.spawn_traced(join_lookups(source.clone(), batch.clone(), joined));
        }
        if !asked.is_empty() {
            set.spawn_traced(ask_store(source.clone(), batch.clone(), asked, under_way));
        }
    }

    let first_prices = started + FIRST_PRICES_WAIT;
    loop {
        let next = match wait {
            StoreWait::FirstPrices if has_answer => {
                match tokio::time::timeout_at(first_prices, set.join_next()).await {
                    Ok(next) => next,
                    Err(_) => {
                        // What the slower stores say is kept for the next ask.
                        set.detach_all();
                        break;
                    }
                }
            }
            StoreWait::FirstPrices | StoreWait::AllStores => set.join_next().await,
        };
        match next {
            Some(Ok(answers)) => {
                for answer in answers {
                    has_answer |= !answer.hints.is_empty();
                    if answer.finished {
                        unanswered[answer.card].remove(&answer.store);
                    }
                    unplaced.extend(answer.unplaced);
                    for hint in answer.hints {
                        merge_or_push(&mut hints[answer.card], hint);
                    }
                }
                // Records another store added to the pool since may name the
                // cards of these answers, so they are placed once more. Until
                // then their stores have not answered.
                let added = batch.additions.load(std::sync::atomic::Ordering::SeqCst);
                let (again, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut unplaced)
                    .into_iter()
                    .partition(|held| held.seen < added);
                unplaced = waiting;
                if !again.is_empty() {
                    for held in &again {
                        unanswered[held.card].insert(store_of(held.source.as_ref()));
                    }
                    set.spawn_traced(place_again(batch.clone(), again));
                }
            }
            Some(Err(err)) => {
                tracing::debug!(error = %err, "purchase_hints task join failed");
            }
            None => break,
        }
    }

    for (card, store, hint) in aging {
        if unanswered[card].contains(&store) {
            merge_or_push(&mut hints[card], hint);
        }
    }
    let mut out = Vec::with_capacity(queries.len());
    for ((query, mut found), unanswered) in queries.iter().zip(hints).zip(unanswered) {
        // A linked library's card keeps the store link and price that
        // library gave, which no store here may be able to give again.
        if let Some(library) = library {
            match linked_hints(library, query).await {
                Ok(linked) => {
                    for hint in linked {
                        merge_or_push(&mut found, hint);
                    }
                }
                Err(err) => tracing::debug!(error = %err, "linked purchase hint not read"),
            }
        }
        let preferred = preferred_source_set(&query.preferred_sources);
        sort_hints_for_display(&mut found, &preferred);
        let best = best_purchase_hint_preferring(&found, &preferred)
            .map(|h| best_hint_for_caller(h, &preferred));
        let member_stores = member_stores(&found, &preferred);
        out.push(Ok(PurchaseHintsResponse {
            hints: found,
            best,
            member_stores,
            incomplete: !unanswered.is_empty(),
            unanswered: unanswered
                .into_iter()
                .map(|(id, _)| id)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect(),
        }));
    }
    out
}

/// The product the card itself names at the store `source`, which the store
/// is asked about.
pub(crate) fn product_at(query: &PurchaseHintsQuery, source: &str) -> Option<String> {
    card_editions(query)
        .into_iter()
        .find(|(named, _)| named.eq_ignore_ascii_case(source))
        .map(|(_, product)| product)
}

/// A card as the pool knows it: its own store products, in `region`.
pub(crate) fn stored_card(
    registry: &SourceRegistry,
    query: &PurchaseHintsQuery,
    region: &str,
) -> StoredCard {
    let products = card_editions(query)
        .into_iter()
        .filter_map(|(source, product)| {
            let plugin_key = registry.get(&source)?.plugin_key().to_string();
            Some(ListedProduct::new(plugin_key, region, product))
        })
        .collect();
    StoredCard {
        products,
        found: Vec::new(),
        recordings: BTreeSet::new(),
        marketplace: region.to_string(),
    }
}

/// The stored prices of the cards some store has no recent answer for. A
/// failed read stores nothing in the way of asking the stores: it is logged
/// and leaves the batch without them.
async fn stored_prices(
    registry: &SourceRegistry,
    library: &bookclerk_library::LibraryStore,
    queries: &[PurchaseHintsQuery],
    regions: &[String],
) -> StoredPrices {
    let sources = registry.all();
    let cards = queries
        .iter()
        .zip(regions)
        .enumerate()
        .filter(|(_, (query, region))| {
            sources.iter().any(|source| {
                let key = store_answer_key(source.as_ref(), query, region);
                kept_answer(&key).is_none()
            })
        })
        .map(|(index, (query, region))| (index, stored_card(registry, query, region)))
        .collect();
    StoredPrices::read(library, cards)
        .await
        .unwrap_or_else(|err| {
            tracing::debug!(error = %err, "stored prices not read");
            StoredPrices::default()
        })
}

/// What the lookups of one batch share. They own it, so they can outlive
/// the request.
struct Batch {
    /// The stores.
    registry: SourceRegistry,
    /// The library whose pool places title-search records, if any.
    library: Option<bookclerk_library::LibraryStore>,
    /// The cards.
    queries: Vec<PurchaseHintsQuery>,
    /// Each card's marketplace, by index.
    regions: Vec<String>,
    /// What the library knows each card as, by index; empty for a page of
    /// cards, whose own products say it.
    works: Vec<Option<WatchedWork>>,
    /// When a store still working counts as timed out.
    deadline: tokio::time::Instant,
    /// How many times a store's records were added to the pool for this
    /// batch, counted once they are there.
    additions: std::sync::atomic::AtomicUsize,
}

impl Batch {
    /// Names what `store` answers about the card at `index`
    /// ([`watched_answer_key`]).
    fn answer_key(&self, store: &dyn bookclerk_source::ContentSource, index: usize) -> String {
        let work = self.works.get(index).and_then(Option::as_ref);
        watched_answer_key(store, &self.queries[index], &self.regions[index], work)
    }

    /// Counts one more time that a store's records reached the pool.
    fn note_addition(&self) {
        self.additions
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Waits for lookups another batch started, then reads what they kept. A
/// lookup cancelled before its end, because its page was left, is made here
/// instead.
///
/// # Arguments
///
/// * `source` - The store.
/// * `batch` - The batch that waits.
/// * `joined` - Its cards, each with the channel of the lookup it waits for.
///
/// # Returns
///
/// The cards the store answered.
async fn join_lookups(
    source: std::sync::Arc<dyn bookclerk_source::ContentSource>,
    batch: std::sync::Arc<Batch>,
    mut joined: Vec<JoinedCard>,
) -> Vec<CardAnswer> {
    let mut out = Vec::new();
    // Another batch may make a cancelled lookup again first; then this one
    // waits for that. The deadline ends it.
    while !joined.is_empty() {
        let mut cancelled = Vec::new();
        for (card, mut lookup) in std::mem::take(&mut joined) {
            let ended =
                tokio::time::timeout_at(batch.deadline, lookup.wait_for(|over| *over)).await;
            let Ok(ended) = ended.map(|ended| ended.is_ok()) else {
                return out;
            };
            let key = batch.answer_key(source.as_ref(), card);
            if let Some(hints) = kept_answer(&key) {
                // The other batch may have added its records to the pool.
                batch.note_addition();
                out.push(CardAnswer {
                    store: store_of(source.as_ref()),
                    card,
                    hints,
                    finished: true,
                    unplaced: None,
                });
            } else if !ended {
                cancelled.push((card, key));
            }
        }
        let (under_way, asked, again) = UnderWay::claim(cancelled);
        if !asked.is_empty() {
            out.extend(ask_store(source.clone(), batch.clone(), asked, under_way).await);
        }
        joined = again;
    }
    out
}

/// Asks one store about a batch's cards, places the records it returned,
/// and keeps each finished answer for [`STORE_ANSWER_TTL`].
///
/// # Arguments
///
/// * `source` - The store.
/// * `batch` - The batch.
/// * `asked` - The indexes of the cards to ask about.
/// * `under_way` - Their mark, held until the answers are kept.
///
/// # Returns
///
/// One answer per card, or none when the store failed or ran out of time.
async fn ask_store(
    source: std::sync::Arc<dyn bookclerk_source::ContentSource>,
    batch: std::sync::Arc<Batch>,
    asked: Vec<usize>,
    under_way: UnderWay,
) -> Vec<CardAnswer> {
    let out = ask_store_now(&source, &batch, asked).await;
    // Only now, so a batch that waited for these lookups finds them kept.
    under_way.finish();
    out
}

/// [`ask_store`] without the mark.
async fn ask_store_now(
    source: &std::sync::Arc<dyn bookclerk_source::ContentSource>,
    batch: &Batch,
    asked: Vec<usize>,
) -> Vec<CardAnswer> {
    let id = source.id().to_string();
    let opts: Vec<PurchaseHintOpts> = asked
        .iter()
        .map(|&i| store_query_opts(&batch.queries[i], &batch.regions[i], source.as_ref()))
        .collect();
    let outcome =
        tokio::time::timeout_at(batch.deadline, source.purchase_hint_answers(&opts)).await;
    let now = std::time::Instant::now();
    let answers = match outcome {
        Ok(Ok(answers)) => {
            note_store_outcome(&id, false, now);
            answers
        }
        Ok(Err(bookclerk_source::SourceError::RateLimited(wait))) => {
            note_store_rate_limit(&id, wait, now);
            return Vec::new();
        }
        Ok(Err(err)) => {
            note_store_outcome(&id, false, now);
            tracing::debug!(source = %id, error = %err, "purchase_hints failed");
            return Vec::new();
        }
        Err(_) => {
            note_store_outcome(&id, true, now);
            tracing::debug!(source = %id, "purchase_hints timed out");
            return Vec::new();
        }
    };
    let store = StoreAnswers {
        plugin_key: source.plugin_key().to_string(),
        asked,
        answers,
    };
    keep_prices(batch, &store, &opts);
    settle_answers(source, batch, store, PoolRecords::New).await
}

/// What the library knows a watched book as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchedWork {
    /// The work (`works.id`).
    pub work_id: String,
    /// The edition it is watched in (`editions.id`); `None` when any
    /// recording of the work will do.
    pub edition_id: Option<String>,
}

/// What a store said when it was asked about a watched book.
pub(crate) struct WatchAnswer {
    /// The book's index among the ones asked about.
    pub card: usize,
    /// Whether the store sells it.
    pub sold: bool,
    /// The product it named, the cheapest of several.
    pub hint: Option<PurchaseHint>,
}

/// Asks one store what books cost now, to keep the prices rather than show
/// them. A book the store answered about a moment ago is not asked about
/// again.
///
/// # Arguments
///
/// * `source` - The store.
/// * `registry` - Every store.
/// * `library` - Keeps the prices.
/// * `queries` - The books.
///
/// # Returns
///
/// An answer for each book the store finished; none when it failed, ran out
/// of time ([`BATCH_DEADLINE`]) or asked to slow down.
pub(crate) async fn watch_store(
    source: std::sync::Arc<dyn bookclerk_source::ContentSource>,
    registry: &SourceRegistry,
    library: &bookclerk_library::LibraryStore,
    books: Vec<(PurchaseHintsQuery, Option<WatchedWork>)>,
) -> Vec<WatchAnswer> {
    let (queries, works): (Vec<_>, Vec<_>) = books.into_iter().unzip();
    let regions: Vec<String> = queries.iter().map(query_region).collect();
    let mut out = Vec::new();
    let mut missing = Vec::new();
    for (card, ((query, region), work)) in queries.iter().zip(&regions).zip(&works).enumerate() {
        let key = watched_answer_key(source.as_ref(), query, region, work.as_ref());
        match kept_answer(&key) {
            Some(kept) => out.push(WatchAnswer {
                card,
                sold: !kept.is_empty(),
                hint: best_purchase_hint(&kept).cloned(),
            }),
            None => missing.push((card, key)),
        }
    }
    let batch = std::sync::Arc::new(Batch {
        registry: registry.clone(),
        library: Some(library.clone()),
        queries,
        regions,
        works,
        deadline: tokio::time::Instant::now() + BATCH_DEADLINE,
        additions: std::sync::atomic::AtomicUsize::new(0),
    });
    let (under_way, asked, joined) = UnderWay::claim(missing);
    let mut answers = Vec::new();
    if !asked.is_empty() {
        answers = ask_store(source.clone(), batch.clone(), asked, under_way).await;
    }
    if !joined.is_empty() {
        answers.extend(join_lookups(source, batch, joined).await);
    }
    out.extend(
        answers
            .into_iter()
            .filter(|a| a.finished)
            .map(|a| WatchAnswer {
                card: a.card,
                // A record that could not be placed yet is one the store sells.
                sold: !a.hints.is_empty() || a.unplaced.is_some(),
                hint: best_purchase_hint(&a.hints).cloned(),
            }),
    );
    out
}

/// Writes the prices of a store's bare hints to the listings the pool has
/// for them, in the background. A title search's records carry theirs into
/// the pool themselves ([`spawn_placement`]).
///
/// A product the store was asked about and no longer sells ([`not_sold`])
/// loses its stored price the same way, so that price can't answer for the
/// store once this process has forgotten what the store said.
///
/// # Arguments
///
/// * `batch` - The batch.
/// * `store` - What the store answered.
/// * `opts` - What it was asked, in the order of its answers.
fn keep_prices(batch: &Batch, store: &StoreAnswers, opts: &[PurchaseHintOpts]) {
    let Some(library) = batch.library.clone() else {
        return;
    };
    let now = chrono::Utc::now();
    let mut offers = Vec::new();
    let mut gone = Vec::new();
    for ((&card, answer), opts) in store.asked.iter().zip(&store.answers).zip(opts) {
        let region = batch.regions.get(card).map_or("us", String::as_str);
        if let Some(product_id) = not_sold(opts, answer) {
            gone.push(ListedProduct::new(
                store.plugin_key.clone(),
                region,
                product_id,
            ));
        }
        let (Some(hint), true) = (&answer.hint, answer.records.is_empty()) else {
            continue;
        };
        let product = ListedProduct::new(store.plugin_key.clone(), region, hint.product_id.clone());
        let hint = hint.clone().decode_html_entities();
        offers.extend(
            offers_of_hint(&hint, now)
                .into_iter()
                .map(|offer| (product.clone(), offer)),
        );
    }
    if offers.is_empty() && gone.is_empty() {
        return;
    }
    let writing = crate::stored_prices::PriceWrite::begin();
    bookclerk_config::task::spawn(async move {
        let _writing = writing;
        // See `spawn_placement`: the semaphore is never closed.
        let _slot = placement_slots().acquire().await.ok();
        if let Err(err) = library.record_product_offers(&offers).await {
            tracing::debug!(error = %err, "store prices not kept");
        }
        if let Err(err) = library.forget_product_offers(&gone, now).await {
            tracing::debug!(error = %err, "prices of titles no longer sold not dropped");
        }
    });
}

/// The product a store was asked about by its own id and no longer sells: it
/// finished the lookup and named that product nowhere. A product it still
/// names without a price is not one, as a plugin also answers so when it
/// could not read the price.
fn not_sold<'a>(opts: &'a PurchaseHintOpts, answer: &PricedAnswer) -> Option<&'a str> {
    let asked = opts.product_id.as_deref()?;
    let named = answer
        .hint
        .iter()
        .map(|hint| &hint.product_id)
        .chain(answer.records.iter().map(|record| &record.hint.product_id))
        .any(|product_id| product_id.trim().eq_ignore_ascii_case(asked.trim()));
    (opts.lookup == PriceLookup::Product && !answer.incomplete && !named).then_some(asked)
}

/// Places answers whose cards the pool lacked again, now that another store
/// added records. Their own records are in the pool already.
///
/// # Arguments
///
/// * `batch` - The batch.
/// * `held` - The answers, of any store.
///
/// # Returns
///
/// One answer per held one.
async fn place_again(batch: std::sync::Arc<Batch>, held: Vec<UnplacedAnswer>) -> Vec<CardAnswer> {
    let mut stores = std::collections::BTreeMap::new();
    for UnplacedAnswer {
        source,
        card,
        answer,
        seen: _,
        unresolved,
    } in held
    {
        let (_, store, missed) = stores.entry(store_of(source.as_ref())).or_insert_with(|| {
            let plugin_key = source.plugin_key().to_string();
            let store = StoreAnswers {
                plugin_key,
                asked: Vec::new(),
                answers: Vec::new(),
            };
            (source, store, false)
        });
        *missed |= unresolved;
        store.asked.push(card);
        store.answers.push(answer);
    }
    let mut out = Vec::new();
    for (source, store, unresolved) in stores.into_values() {
        let records = PoolRecords::Held { unresolved };
        out.extend(settle_answers(&source, &batch, store, records).await);
    }
    out
}

/// Places a store's records, turns its answers into hints and keeps the
/// ones that are final.
///
/// # Arguments
///
/// * `source` - The store.
/// * `batch` - The batch.
/// * `store` - What the store answered.
/// * `records` - Whether the pool holds the store's records already.
///
/// # Returns
///
/// One answer per card.
async fn settle_answers(
    source: &std::sync::Arc<dyn bookclerk_source::ContentSource>,
    batch: &Batch,
    store: StoreAnswers,
    records: PoolRecords,
) -> Vec<CardAnswer> {
    let id = source.id().to_string();
    // Read before the pool is, so an addition the placement may have missed
    // always counts as unseen.
    let mut seen = batch.additions.load(std::sync::atomic::Ordering::SeqCst);
    let placed = if batch.library.is_some() && store.has_records() {
        place_records(batch, &store, records).await
    } else {
        None
    };
    if placed.is_some() && records == PoolRecords::New {
        batch.note_addition();
        seen += 1;
    }

    let unresolved = placed.as_ref().is_some_and(|placed| placed.unresolved);
    let mut tally = DropTally::default();
    let mut out = Vec::with_capacity(store.asked.len());
    for (card, answer) in store.asked.into_iter().zip(store.answers) {
        let query = &batch.queries[card];
        let region = &batch.regions[card];
        let opts = store_query_opts(query, region, source.as_ref());
        let pool = placed.as_ref().map(|p| p.view(card, &store.plugin_key));
        let (cards_missing, records_missing) = (tally.card_not_pooled, tally.record_not_pooled);
        let hints = evaluate_answer(&id, query, &opts, &answer, pool, &mut tally);
        // The pool did not hold the card's own editions yet, which another
        // store's records can change. A card that names none never will be.
        let unplaced_card =
            tally.card_not_pooled > cards_missing && !card_editions(query).is_empty();
        // Records the pool could not place this time may hide the card's
        // price, so the store is asked again.
        let unread = batch.library.is_some() && placed.is_none() && !answer.records.is_empty();
        let missed = unresolved && tally.record_not_pooled > records_missing;
        let finished = !answer.incomplete && !unread && !missed;
        if finished && !unplaced_card {
            store_answer_cache().insert(batch.answer_key(source.as_ref(), card), hints.clone());
        }
        out.push(CardAnswer {
            store: store_of(source.as_ref()),
            card,
            hints,
            finished,
            unplaced: unplaced_card.then(|| UnplacedAnswer {
                source: source.clone(),
                card,
                answer,
                seen,
                unresolved,
            }),
        });
    }
    tally.log(&id);
    out
}

/// Stores one store's title-search records in the listing pool, which says
/// which recording each one is, within what is left of the batch's time.
///
/// The placement runs as its own task ([`spawn_placement`]): when the
/// deadline cuts the wait short, the writes still finish, so the next ask
/// for these cards reads records the pool already holds instead of writing
/// them all again.
///
/// # Returns
///
/// Where the pool placed the records, or `None` when it could not say in
/// time.
async fn place_records(
    batch: &Batch,
    store: &StoreAnswers,
    records: PoolRecords,
) -> Option<Placement> {
    let place = spawn_placement(batch, store, records)?;
    match tokio::time::timeout_at(batch.deadline, place).await {
        Ok(Ok(Ok(placed))) => Some(placed),
        Ok(Ok(Err(err))) => {
            tracing::debug!(
                cards = store.asked.len(),
                error = %err,
                "purchase-hint records not placed"
            );
            None
        }
        Ok(Err(err)) => {
            tracing::debug!(
                cards = store.asked.len(),
                error = %err,
                "purchase-hint placement task failed"
            );
            None
        }
        Err(_) => {
            tracing::debug!(
                cards = store.asked.len(),
                "purchase-hint records not placed before the deadline; placement continues in the background"
            );
            None
        }
    }
}

/// The hints a linked library's card carries: for each of its store
/// editions, the store page that library gave and the non-member price it
/// quoted (while current), read from the `library:<id>` listings in the
/// pool. Empty for a card from any other source, or one the pool no longer
/// holds.
///
/// # Errors
///
/// Returns the library read error.
async fn linked_hints(
    library: &bookclerk_library::LibraryStore,
    query: &PurchaseHintsQuery,
) -> Result<Vec<PurchaseHint>> {
    let (Some(source), Some(product)) = (
        query.candidate_source.as_deref(),
        query.candidate_product_id.as_deref(),
    ) else {
        return Ok(Vec::new());
    };
    if !source.starts_with(bookclerk_library::LINKED_SOURCE_PREFIX) {
        return Ok(Vec::new());
    }
    // The card's own listing, then its other stores' under the same
    // linked install.
    let mut products = vec![product.to_string()];
    for edition in &query.store_editions {
        if edition
            .source
            .starts_with(bookclerk_library::LINKED_SOURCE_PREFIX)
        {
            continue;
        }
        let linked = format!("{}:{}", edition.source, edition.product_id);
        if !products.contains(&linked) {
            products.push(linked);
        }
    }
    let mut hints = Vec::new();
    for product in &products {
        if let Some(hint) = linked_hint(library, source, product).await? {
            hints.push(hint);
        }
    }
    Ok(hints)
}

/// The hint of one linked listing, `product` (`<store>:<product>`) of
/// `source` (`library:<id>`), or `None` when the pool no longer holds it.
///
/// # Errors
///
/// Returns the library read error.
async fn linked_hint(
    library: &bookclerk_library::LibraryStore,
    source: &str,
    product: &str,
) -> Result<Option<PurchaseHint>> {
    let Some((store, store_product)) = crate::linked::linked_store_edition(source, product) else {
        return Ok(None);
    };
    let Some(listing) = library.linked_listing(source, product).await? else {
        return Ok(None);
    };
    let candidate = crate::pool::candidate_from_listing(source, &listing, chrono::Utc::now());
    let url = candidate
        .store_url
        .filter(|url| bookclerk_node_proto::is_linked_url(url));
    let mut hint = PurchaseHint::link(store, store_product, Some(candidate.title), url);
    hint.price_cents = candidate.price_cents;
    hint.list_price_cents = candidate.price_cents;
    hint.currency = candidate.currency;
    hint.list_price_label.clone_from(&candidate.price_label);
    hint.price_label = candidate.price_label;
    Ok(Some(hint))
}

/// Whether the listing pool holds a store's records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PoolRecords {
    /// The store just returned them, so they are written first.
    New,
    /// An earlier placement of this batch wrote them.
    Held {
        /// [`Placement::unresolved`] of that placement.
        unresolved: bool,
    },
}

/// What one store answered for a batch: the cards and answers, in order.
struct StoreAnswers {
    /// The store's PluginKey, which names its listings in the pool.
    plugin_key: String,
    /// The indexes of the batch's queries it was asked about.
    asked: Vec<usize>,
    /// Its answers, in the same order.
    answers: Vec<PricedAnswer>,
}

impl StoreAnswers {
    /// Whether any answer carries title-search records to place.
    fn has_records(&self) -> bool {
        self.answers.iter().any(|answer| !answer.records.is_empty())
    }
}

/// What the listing pool says about a batch's cards and records.
#[derive(Debug, Default)]
struct Placement {
    /// The recordings (expression ids) of each card's own editions, by
    /// query index; a card the pool knows nothing of is left out.
    cards: HashMap<usize, BTreeSet<String>>,
    /// The recordings the pool placed each product in, in the marketplace
    /// its card was asked about.
    expressions: HashMap<ListedProduct, BTreeSet<String>>,
    /// Each query's marketplace, by index, which scopes its records.
    regions: Vec<String>,
    /// Whether a valid record was left out of the pool because other writers
    /// kept changing its rows, so asking again may place it. A record that
    /// is no valid listing never is, and does not count.
    unresolved: bool,
}

/// One card's view of a [`Placement`], for one store's answer.
#[derive(Clone, Copy)]
struct PoolView<'a> {
    /// The card's recordings; `None` when the pool knows none of its editions.
    card: Option<&'a BTreeSet<String>>,
    /// Every placed product's recordings.
    expressions: &'a HashMap<ListedProduct, BTreeSet<String>>,
    /// The answering store's PluginKey.
    plugin_key: &'a str,
    /// The card's marketplace, which its records were listed in.
    marketplace: &'a str,
}

impl Placement {
    /// Query `index`'s view, for an answer from the store `plugin_key`.
    ///
    /// # Arguments
    ///
    /// * `index` - The query's position in the batch.
    /// * `plugin_key` - The answering store's PluginKey.
    fn view<'a>(&'a self, index: usize, plugin_key: &'a str) -> PoolView<'a> {
        PoolView {
            card: self.cards.get(&index),
            expressions: &self.expressions,
            plugin_key,
            marketplace: self.regions.get(index).map_or("", String::as_str),
        }
    }
}

impl PoolView<'_> {
    /// Where the pool placed `product_id` (from this view's store) relative
    /// to the card's recordings.
    ///
    /// # Arguments
    ///
    /// * `product_id` - The store's product id for the record.
    fn placement(&self, product_id: &str) -> RecordPlacement {
        let Some(card) = self.card else {
            return RecordPlacement::CardNotPooled;
        };
        match self.expressions.get(&ListedProduct::new(
            self.plugin_key,
            self.marketplace,
            product_id,
        )) {
            None => RecordPlacement::RecordNotPooled,
            Some(own) if own.iter().any(|x| card.contains(x)) => RecordPlacement::SameRecording,
            Some(_) => RecordPlacement::OtherRecording,
        }
    }
}

/// Where the pool placed one title-search record, relative to its card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordPlacement {
    /// The pool placed the record in one of the card's recordings.
    SameRecording,
    /// The pool knows none of the card's own editions, so it cannot say.
    CardNotPooled,
    /// The pool holds no placement for the record's product.
    RecordNotPooled,
    /// The pool placed the record only in other recordings than the card's.
    OtherRecording,
}

/// What one store's title-search records came to across a batch, logged
/// once per store instead of once per card, so a burst of drops says why.
#[derive(Debug, Default)]
struct DropTally {
    /// Records the store returned.
    returned: usize,
    /// Records kept for their card.
    kept: usize,
    /// Cards that lost at least one record.
    cards_with_drops: usize,
    /// Records dropped because the pool knows none of the card's editions.
    card_not_pooled: usize,
    /// Records dropped because the pool holds no placement for them.
    record_not_pooled: usize,
    /// Records dropped because the pool placed them in another recording.
    other_recording: usize,
    /// Records dropped because the pool could not be read in time.
    pool_unread: usize,
}

impl DropTally {
    /// Logs the tally under `store` when any record was dropped.
    fn log(&self, store: &str) {
        if self.kept == self.returned {
            return;
        }
        tracing::debug!(
            source = %store,
            returned = self.returned,
            kept = self.kept,
            cards = self.cards_with_drops,
            card_not_pooled = self.card_not_pooled,
            record_not_pooled = self.record_not_pooled,
            other_recording = self.other_recording,
            pool_unread = self.pool_unread,
            "dropped title-search records that are not the card's recording"
        );
    }
}

/// Most placements running at once in the background. A placement whose
/// request already answered keeps writing; more requests than this wait
/// for a slot, so a burst of slow batches cannot pile up pool writes on a
/// small node.
const MAX_PLACEMENTS: usize = 2;

/// The slots [`spawn_placement`] takes.
fn placement_slots() -> &'static tokio::sync::Semaphore {
    static SLOTS: std::sync::OnceLock<tokio::sync::Semaphore> = std::sync::OnceLock::new();
    SLOTS.get_or_init(|| tokio::sync::Semaphore::new(MAX_PLACEMENTS))
}

/// Stores every title-search record of a store's answers in the listing pool
/// and reads which recording each record and each card's own editions are,
/// as a task of its own.
///
/// Everything the task needs is copied out first, so it outlives the
/// lookup: when that stops waiting at its deadline, the writes still
/// finish and the next batch for the same cards finds them pooled.
///
/// # Arguments
///
/// * `batch` - The cards, and the library holding the pool.
/// * `store` - What the store answered.
/// * `records` - Whether the pool holds the records already, so they are
///   only read.
///
/// # Returns
///
/// The task; it answers the library error from storing the records or
/// reading the pool. `None` without a library.
fn spawn_placement(
    batch: &Batch,
    store: &StoreAnswers,
    records: PoolRecords,
) -> Option<tokio::task::JoinHandle<Result<Placement>>> {
    let library = batch.library.clone()?;
    let now = chrono::Utc::now();
    let mut listings = Vec::new();
    let mut pairs: Vec<ListedProduct> = Vec::new();
    let region_of = |i: usize| batch.regions.get(i).map_or("us", String::as_str);
    for (&i, answer) in store.asked.iter().zip(&store.answers) {
        let region = region_of(i);
        for priced in &answer.records {
            let mut listing =
                crate::pool::catalog_listing(&store.plugin_key, region, &priced.record, now);
            let offers = offers_of_hint(&priced.hint.clone().decode_html_entities(), now);
            if !offers.is_empty() {
                listing.offers = offers;
            }
            listings.push(listing);
            pairs.push(ListedProduct::new(
                store.plugin_key.clone(),
                region,
                priced.record.product_id.clone(),
            ));
        }
    }
    let key_of = |source: &str| {
        batch
            .registry
            .get(source)
            .map(|s| s.plugin_key().to_string())
    };
    let card_pairs: Vec<(usize, Vec<ListedProduct>)> = store
        .asked
        .iter()
        .filter_map(|&i| batch.queries.get(i).map(|q| (i, q)))
        .map(|(i, query)| {
            let own = card_editions(query)
                .into_iter()
                .filter_map(|(source, product)| {
                    Some(ListedProduct::new(key_of(&source)?, region_of(i), product))
                })
                .collect();
            (i, own)
        })
        .collect();
    // The cards the library knows by their work, once their own products
    // say nothing.
    let by_work: Vec<(usize, (String, Option<String>))> = store
        .asked
        .iter()
        .filter_map(|&i| {
            let known = batch.works.get(i)?.clone()?;
            Some((i, (known.work_id, known.edition_id)))
        })
        .collect();
    let regions = batch.regions.clone();
    Some(bookclerk_config::task::spawn(async move {
        if listings.is_empty() {
            return Ok(Placement::default());
        }
        // A closed semaphore never happens (it is never closed); placing
        // without a slot is then still correct, only unthrottled.
        let _slot = placement_slots().acquire().await.ok();
        let unresolved = match records {
            PoolRecords::New => {
                let stored = library.record_catalog_listings(&listings).await?;
                stored.unresolved > 0
            }
            PoolRecords::Held { unresolved } => unresolved,
        };
        pairs.extend(card_pairs.iter().flat_map(|(_, own)| own.iter().cloned()));
        pairs.sort();
        pairs.dedup();
        let expressions = library.listing_expressions(&pairs).await?;
        let mut cards: HashMap<usize, BTreeSet<String>> = card_pairs
            .into_iter()
            .filter_map(|(i, own)| {
                let recordings: BTreeSet<String> = own
                    .iter()
                    .filter_map(|pair| expressions.get(pair))
                    .flatten()
                    .cloned()
                    .collect();
                (!recordings.is_empty()).then_some((i, recordings))
            })
            .collect();
        // After the records were stored: they may be the work's first.
        let (known, books): (Vec<usize>, Vec<_>) = by_work
            .into_iter()
            .filter(|(i, _)| !cards.contains_key(i))
            .unzip();
        let recordings = library.watched_recordings(&books).await?;
        cards.extend(
            known
                .into_iter()
                .zip(recordings)
                .filter(|(_, recordings)| !recordings.is_empty()),
        );
        Ok(Placement {
            cards,
            expressions,
            regions,
            unresolved,
        })
    }))
}

/// Whether a record carries the card's own ISBN or ASIN.
///
/// # Arguments
///
/// * `record` - A listing a store's title search returned.
/// * `query` - The card being priced.
fn record_names_card(record: &bookclerk_source::CatalogHit, query: &PurchaseHintsQuery) -> bool {
    let isbn = query
        .isbn
        .as_deref()
        .map(bookclerk_enrich::canonicalize_isbn)
        .filter(|s| !s.is_empty());
    let asin = query
        .asin
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_uppercase);
    record.identifiers.iter().any(|id| match id.scheme {
        bookclerk_source::records::IdentifierScheme::Isbn => isbn
            .as_deref()
            .is_some_and(|isbn| bookclerk_enrich::canonicalize_isbn(&id.value) == isbn),
        bookclerk_source::records::IdentifierScheme::Asin => asin
            .as_deref()
            .is_some_and(|asin| id.value.trim().eq_ignore_ascii_case(asin)),
        // A card names no Open Library, Hardcover, catalog or source id to
        // compare.
        bookclerk_source::records::IdentifierScheme::OpenLibraryEdition
        | bookclerk_source::records::IdentifierScheme::OpenLibraryWork
        | bookclerk_source::records::IdentifierScheme::HardcoverBook
        | bookclerk_source::records::IdentifierScheme::HardcoverEdition
        | bookclerk_source::records::IdentifierScheme::CatalogEdition
        | bookclerk_source::records::IdentifierScheme::CatalogWork
        | bookclerk_source::records::IdentifierScheme::SourceEdition
        | bookclerk_source::records::IdentifierScheme::SourceWork => false,
    })
}

/// The hints one store's answer adds to a card.
///
/// - Records (a title search's listings): each one that carries the card's
///   ISBN or ASIN, or that the pool placed in the card's recording. The
///   store's own pick is not used, and titles are never compared.
/// - An exact ISBN or ASIN lookup the store declared: its hint.
/// - A bare hint for the product the card already names at a trusted
///   store: that hint.
/// - Any other bare hint (a store that returns no records): kept when its
///   title and authors match the card's, as before records existed.
///
/// # Arguments
///
/// * `store` - The store's id, which the hints are shown under.
/// * `query` - The card being priced.
/// * `opts` - What the store was asked.
/// * `answer` - What it answered.
/// * `pool` - Where the listing pool placed the card and the records;
///   `None` when there is no pool or it could not be read in time.
///
/// # Returns
///
/// The hints to merge into the card's response.
fn evaluate_answer(
    store: &str,
    query: &PurchaseHintsQuery,
    opts: &PurchaseHintOpts,
    answer: &PricedAnswer,
    pool: Option<PoolView<'_>>,
    tally: &mut DropTally,
) -> Vec<PurchaseHint> {
    if !answer.records.is_empty() {
        let mut kept = Vec::new();
        for priced in &answer.records {
            let keep = if record_names_card(&priced.record, query) {
                true
            } else {
                match pool.map(|pool| pool.placement(&priced.record.product_id)) {
                    Some(RecordPlacement::SameRecording) => true,
                    Some(RecordPlacement::CardNotPooled) => {
                        tally.card_not_pooled += 1;
                        false
                    }
                    Some(RecordPlacement::RecordNotPooled) => {
                        tally.record_not_pooled += 1;
                        false
                    }
                    Some(RecordPlacement::OtherRecording) => {
                        tally.other_recording += 1;
                        false
                    }
                    None => {
                        tally.pool_unread += 1;
                        false
                    }
                }
            };
            tally.returned += 1;
            if keep {
                tally.kept += 1;
                kept.push(PurchaseHint::from_source_hint(store, priced.hint.clone()));
            }
        }
        if kept.len() < answer.records.len() {
            tally.cards_with_drops += 1;
        }
        return kept;
    }
    let Some(hint) = answer.hint.clone() else {
        return Vec::new();
    };
    let mapped = PurchaseHint::from_source_hint(store, hint);
    let exact = matches!(opts.lookup, PriceLookup::Isbn | PriceLookup::Asin);
    let trusted_product = seed_source_is_trusted(store)
        && opts
            .product_id
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
    if exact
        || trusted_product
        || catalog_hint_matches_query(
            opts.title.as_deref().unwrap_or(""),
            opts.authors.as_deref(),
            &mapped,
        )
    {
        vec![mapped]
    } else {
        tracing::debug!(
            source = %store,
            product_id = %mapped.product_id,
            hint_title = ?mapped.title,
            "dropping batch purchase hint that failed title match"
        );
        Vec::new()
    }
}

/// What one store is asked about one query in a batch, the strongest way
/// the store supports.
///
/// 1. The product the query already knows for that store (its own card,
///    or a listed edition): `lookup = product`, so the store needs no search.
/// 2. The card's ISBN, when the store declared exact ISBN lookups.
/// 3. The card's ASIN, when the store declared exact ASIN lookups.
/// 4. Otherwise a title search (`lookup = title`), whose records the host
///    evaluates (see [`evaluate_answer`]).
///
/// Every field the query has is still sent, for guests that predate
/// `lookup`.
///
/// # Arguments
///
/// * `query` - The card.
/// * `region` - The card's marketplace.
/// * `store` - The store being asked.
fn store_query_opts(
    query: &PurchaseHintsQuery,
    region: &str,
    store: &dyn bookclerk_source::ContentSource,
) -> PurchaseHintOpts {
    let id = store.id();
    let own = query
        .candidate_source
        .as_deref()
        .is_some_and(|s| s.eq_ignore_ascii_case(id))
        .then(|| query.candidate_product_id.clone())
        .flatten();
    let edition = query
        .store_editions
        .iter()
        .find(|e| e.source.eq_ignore_ascii_case(id))
        .map(|e| e.product_id.clone());
    let clean = |v: Option<&str>| {
        v.map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let product_id = clean(own.as_deref()).or_else(|| clean(edition.as_deref()));
    let isbn = clean(query.isbn.as_deref());
    let asin = clean(query.asin.as_deref());
    let title = clean(Some(&query.title));
    let lookup = if product_id.is_some() {
        PriceLookup::Product
    } else if isbn.is_some() && store.answers_price_by_isbn() {
        PriceLookup::Isbn
    } else if asin.is_some() && store.answers_price_by_asin() {
        PriceLookup::Asin
    } else if title.is_some() {
        PriceLookup::Title
    } else {
        PriceLookup::Unspecified
    };
    PurchaseHintOpts {
        product_id,
        title,
        authors: clean(query.authors.as_deref()),
        asin,
        isbn,
        region: region.to_string(),
        with_price: true,
        lookup,
    }
}

/// The trusted store links one query carries before any store is asked.
fn seeded_hints(query: &PurchaseHintsQuery, region: &str) -> Vec<PurchaseHint> {
    let title = query.title.trim();
    let mut hints = Vec::new();
    for ed in &query.store_editions {
        if !seed_source_is_trusted(&ed.source) {
            continue;
        }
        if let Some(seed) =
            seed_purchase_hint(&ed.source, &ed.product_id, Some(title.to_string()), region)
        {
            push_dedupe(&mut hints, seed);
        }
    }
    if let (Some(source), Some(pid)) = (
        query.candidate_source.as_deref(),
        query.candidate_product_id.as_deref(),
    ) {
        if seed_source_is_trusted(source) {
            if let Some(seed) = seed_purchase_hint(source, pid, Some(title.to_string()), region) {
                push_dedupe(&mut hints, seed);
            }
        }
    }
    if let Some(asin) = query
        .asin
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
    {
        push_dedupe(
            &mut hints,
            audible_hint(asin, Some(title.to_string()), region),
        );
    }
    hints
}

/// Timeouts in a row after which a store's price lookups are skipped.
pub const BREAKER_TRIP_TIMEOUTS: u32 = 3;

/// How long a tripped store is skipped. After that, lookups ask it again,
/// and [`BREAKER_TRIP_TIMEOUTS`] more timeouts in a row pause it again.
pub const BREAKER_OPEN_FOR: Duration = Duration::from_secs(5 * 60);

/// How long a store that asked to slow down without saying for how long
/// is left alone the first time; each repeat doubles it.
pub const RATE_LIMIT_FIRST_PAUSE: Duration = Duration::from_secs(60);

/// Longest pause a rate limit can grow to by doubling, and the most a
/// store's own `Retry-After` is honored for.
pub const RATE_LIMIT_MAX_PAUSE: Duration = Duration::from_secs(15 * 60);

/// One store's recent price-lookup failures.
#[derive(Debug, Clone, Copy, Default)]
struct StoreBreaker {
    /// Timeouts since the store last answered.
    timeouts: u32,
    /// When the breaker tripped on timeouts, while it is open.
    tripped_at: Option<std::time::Instant>,
    /// Until when the store asked to be left alone.
    paused_until: Option<std::time::Instant>,
    /// Rate limits in a row, each doubling the next default pause.
    rate_limits: u32,
}

impl StoreBreaker {
    /// True when the store should be skipped right now.
    fn is_open(&self, now: std::time::Instant) -> bool {
        self.tripped_at
            .is_some_and(|at| now.duration_since(at) < BREAKER_OPEN_FOR)
            || self.paused_until.is_some_and(|until| now < until)
    }

    /// Records a timeout; trips after [`BREAKER_TRIP_TIMEOUTS`] in a row.
    fn timed_out(&mut self, now: std::time::Instant) {
        self.timeouts = self.timeouts.saturating_add(1);
        if self.timeouts >= BREAKER_TRIP_TIMEOUTS {
            self.tripped_at = Some(now);
            self.timeouts = 0;
        }
    }

    /// Records the store asking to slow down: paused for `wait` when it said
    /// (capped at [`RATE_LIMIT_MAX_PAUSE`]), else for a default that doubles
    /// on each rate limit in a row.
    fn rate_limited(&mut self, now: std::time::Instant, wait: Option<Duration>) {
        let pause = match wait {
            Some(wait) => wait.min(RATE_LIMIT_MAX_PAUSE),
            None => RATE_LIMIT_FIRST_PAUSE
                .saturating_mul(1u32 << self.rate_limits.min(10))
                .min(RATE_LIMIT_MAX_PAUSE),
        };
        self.rate_limits = self.rate_limits.saturating_add(1);
        self.paused_until = Some(now + pause);
    }

    /// Records an answer (or a failure that was not a timeout or a rate
    /// limit): the store is reachable and willing, so the breaker closes.
    fn answered(&mut self) {
        *self = Self::default();
    }
}

/// Records a store asking to slow down.
pub(crate) fn note_store_rate_limit(store: &str, wait: Option<Duration>, now: std::time::Instant) {
    if let Ok(mut map) = store_breakers().lock() {
        let breaker = map.entry(store.to_string()).or_default();
        breaker.rate_limited(now, wait);
        tracing::info!(
            %store,
            pause_secs = breaker.paused_until.map(|u| u.duration_since(now).as_secs()),
            "price lookups paused: the store asked to slow down"
        );
    }
}

/// Process-wide breaker per store id.
fn store_breakers() -> &'static std::sync::Mutex<HashMap<String, StoreBreaker>> {
    use std::sync::OnceLock;
    static BREAKERS: OnceLock<std::sync::Mutex<HashMap<String, StoreBreaker>>> = OnceLock::new();
    BREAKERS.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// True when `store`'s price lookups are skipped because it kept timing out.
pub(crate) fn store_breaker_open(store: &str, now: std::time::Instant) -> bool {
    store_breakers()
        .lock()
        .map(|map| map.get(store).is_some_and(|b| b.is_open(now)))
        .unwrap_or(false)
}

/// Records how `store`'s lookup ended.
fn note_store_outcome(store: &str, timed_out: bool, now: std::time::Instant) {
    if let Ok(mut map) = store_breakers().lock() {
        let breaker = map.entry(store.to_string()).or_default();
        if timed_out {
            breaker.timed_out(now);
            if breaker.is_open(now) {
                tracing::info!(%store, "price lookups paused after repeated timeouts");
            }
        } else {
            breaker.answered();
        }
    }
}

/// Queries every registered source (8s timeout) and merges title-matched or trusted-id hints.
async fn append_registry_hints(
    registry: &SourceRegistry,
    hints: &mut Vec<PurchaseHint>,
    opts: &PurchaseHintOpts,
    prefer_source: Option<&str>,
) {
    const PER_SOURCE_HINT_TIMEOUT: Duration = Duration::from_secs(8);
    let prefer = prefer_source.map(str::to_string);
    let now = std::time::Instant::now();
    let mut set = tokio::task::JoinSet::new();
    for source in registry.all() {
        let mut call_opts = opts.clone();
        let id = source.id().to_string();
        // A store that kept timing out is left alone for a while.
        if store_breaker_open(&id, now) {
            tracing::debug!(source = %id, "purchase_hint skipped: store paused");
            continue;
        }
        // When the candidate is for this source, prefer its product id.
        if prefer
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case(&id))
        {
            // product_id already set from query
        } else if prefer.is_some() {
            // Candidate belongs to another store — still search by title.
            call_opts.product_id = None;
        }
        set.spawn_traced(async move {
            let outcome =
                tokio::time::timeout(PER_SOURCE_HINT_TIMEOUT, source.purchase_hint(&call_opts))
                    .await;
            (id, call_opts, outcome)
        });
    }

    while let Some(joined) = set.join_next().await {
        let (id, call_opts, outcome) = match joined {
            Ok(v) => v,
            Err(err) => {
                tracing::debug!(error = %err, "purchase_hint task join failed");
                continue;
            }
        };
        let now = std::time::Instant::now();
        let hint = match outcome {
            Ok(Ok(Some(hint))) => {
                note_store_outcome(&id, false, now);
                hint
            }
            Ok(Ok(None)) => {
                note_store_outcome(&id, false, now);
                continue;
            }
            Ok(Err(bookclerk_source::SourceError::RateLimited(wait))) => {
                note_store_rate_limit(&id, wait, now);
                continue;
            }
            Ok(Err(err)) => {
                note_store_outcome(&id, false, now);
                tracing::debug!(source = %id, error = %err, "purchase_hint failed");
                continue;
            }
            Err(_) => {
                note_store_outcome(&id, true, now);
                tracing::debug!(source = %id, "purchase_hint timed out");
                continue;
            }
        };
        let mapped = PurchaseHint::from_source_hint(&id, hint);
        // Audible ASINs are trusted. Libro and soft Magento/Chirp ids need a
        // title match — ISBN alone is not proof of Libro membership.
        let trusted_product = seed_source_is_trusted(&id)
            && call_opts
                .product_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_some();
        if trusted_product
            || catalog_hint_matches_query(
                call_opts.title.as_deref().unwrap_or(""),
                call_opts.authors.as_deref(),
                &mapped,
            )
        {
            merge_or_push(hints, mapped);
        } else {
            tracing::debug!(
                source = %id,
                product_id = %mapped.product_id,
                hint_title = ?mapped.title,
                "dropping registry purchase hint that failed title match"
            );
        }
    }
}

/// Storefronts that may be URL-seeded from product id alone (no live check).
///
/// Libro is intentionally excluded: `libro.fm/audiobooks/{isbn}` 404s for many
/// ISBNs that appear on Audible-only titles.
///
/// # Arguments
///
/// * `source` - Storefront id or filesystem source path, depending on call site.
///
/// # Returns
///
/// `true` when the predicate holds.
pub(crate) fn seed_source_is_trusted(source: &str) -> bool {
    matches!(source.trim().to_ascii_lowercase().as_str(), "audible")
}

/// Whether a title-searched purchase hint is bibliographic enough to keep.
fn catalog_hint_matches_query(
    query_title: &str,
    query_authors: Option<&str>,
    hint: &PurchaseHint,
) -> bool {
    let query_title = query_title.trim();
    if query_title.is_empty() {
        return false;
    }
    let Some(hint_title) = hint
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        // No title on the hit — cannot validate Magento/Chirp first-rank noise.
        return false;
    };
    works_match(query_title, query_authors, hint_title, None)
}

/// Merges price/url/title into an existing source+id row, or appends via [`push_dedupe`].
fn merge_or_push(hints: &mut Vec<PurchaseHint>, hint: PurchaseHint) {
    let key = (
        hint.source.to_ascii_lowercase(),
        hint.product_id.to_ascii_lowercase(),
    );
    if let Some(existing) = hints.iter_mut().find(|h| {
        h.source.eq_ignore_ascii_case(&key.0) && h.product_id.eq_ignore_ascii_case(&key.1)
    }) {
        if existing.price_cents.is_none() && hint.price_cents.is_some() {
            existing.price_cents = hint.price_cents;
            existing.currency = hint.currency.clone();
            existing.price_label = hint.price_label.clone();
            existing.regular_price_cents = hint.regular_price_cents;
            existing.regular_price_label = hint.regular_price_label.clone();
            existing.sale_ends_at = hint.sale_ends_at;
            existing.priced_at = hint.priced_at;
        }
        if existing.credits_accepted.is_none() {
            existing.credit_price = hint.credit_price;
            existing.credits_accepted = hint.credits_accepted;
        }
        if existing.list_price_cents.is_none() && hint.list_price_cents.is_some() {
            existing.list_price_cents = hint.list_price_cents;
            existing.list_price_label = hint.list_price_label.clone();
        }
        if existing.member_price_cents.is_none() && hint.member_price_cents.is_some() {
            existing.member_price_cents = hint.member_price_cents;
            existing.member_price_label = hint.member_price_label.clone();
        }
        if existing.url.is_none() {
            existing.url = hint.url;
        }
        if existing.title.is_none() {
            existing.title = hint.title;
        }
        return;
    }
    push_dedupe(hints, hint);
}

/// Lowercased, non-empty storefront ids the caller has linked accounts for.
pub(crate) fn preferred_source_set(raw: &[String]) -> std::collections::HashSet<String> {
    raw.iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Orders hints by primary `price_cents`; priced rows sort before unpriced ones.
fn cmp_hint_price(a: &PurchaseHint, b: &PurchaseHint) -> std::cmp::Ordering {
    match (a.price_cents, b.price_cents) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

/// Sorts linked storefronts first, then by primary price.
fn sort_hints_for_display(
    hints: &mut [PurchaseHint],
    preferred: &std::collections::HashSet<String>,
) {
    hints.sort_by(|a, b| {
        let a_pref = preferred.contains(&a.source.to_ascii_lowercase());
        let b_pref = preferred.contains(&b.source.to_ascii_lowercase());
        match (a_pref, b_pref) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => cmp_hint_price(a, b),
        }
    });
}

/// Appends a hint unless the same source+id or another row for that source already exists.
fn push_dedupe(hints: &mut Vec<PurchaseHint>, hint: PurchaseHint) {
    let key = (
        hint.source.to_ascii_lowercase(),
        hint.product_id.to_ascii_lowercase(),
    );
    if hints
        .iter()
        .any(|h| h.source.eq_ignore_ascii_case(&key.0) && h.product_id.eq_ignore_ascii_case(&key.1))
    {
        return;
    }
    // One row per source: keep first (usually the proposing / known id).
    if hints
        .iter()
        .any(|h| h.source.eq_ignore_ascii_case(&hint.source))
    {
        return;
    }
    hints.push(hint);
}

/// URL-only Audible catalog link for an uppercase ASIN on the regional `audible.*` host.
fn audible_hint(asin: &str, title: Option<String>, region: &str) -> PurchaseHint {
    let asin = asin.to_ascii_uppercase();
    PurchaseHint::link(
        "audible",
        asin.clone(),
        title,
        Some(format!(
            "https://www.audible{}/pd/{}",
            region_tld(region),
            asin
        )),
    )
}

/// URL-only Libro.fm catalog link; ISBN alone is not proof of catalog membership.
fn libro_hint(isbn_or_slug: &str, title: Option<String>) -> PurchaseHint {
    PurchaseHint::link(
        "libro",
        isbn_or_slug,
        title,
        Some(format!("https://libro.fm/audiobooks/{isbn_or_slug}")),
    )
}

/// Parse `$12.34` / `12.34` / `FREE` into cents.
///
/// # Arguments
///
/// * `raw` - String `raw` for this call.
///
/// # Returns
///
/// `Some(...)` when found / applicable; otherwise `None`.
#[must_use]
pub fn parse_money_label_to_cents(raw: &str) -> Option<i64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if s.eq_ignore_ascii_case("free") || s.eq_ignore_ascii_case("free!") {
        return Some(0);
    }
    let mut num = String::new();
    let mut seen_dot = false;
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
        } else if c == '.' && !seen_dot {
            num.push('.');
            seen_dot = true;
        } else if c == ',' {
            continue;
        } else if !num.is_empty() {
            break;
        }
    }
    if num.is_empty() {
        return None;
    }
    let amount: f64 = num.parse().ok()?;
    Some((amount * 100.0).round() as i64)
}

/// Formats minor units of `currency` into a storefront-style money label.
///
/// # Arguments
///
/// * `cents` - Minor units: cents for most currencies, whole yen for `JPY`.
/// * `currency` - ISO 4217 currency code.
///
/// # Returns
///
/// String result for this operation.
#[must_use]
pub fn format_money_label(cents: i64, currency: &str) -> String {
    bookclerk_source::money_label(cents, currency)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn a_store_breaker_trips_after_repeated_timeouts_and_closes_on_an_answer() {
        let start = std::time::Instant::now();
        let mut breaker = StoreBreaker::default();
        for _ in 1..BREAKER_TRIP_TIMEOUTS {
            breaker.timed_out(start);
            assert!(!breaker.is_open(start));
        }
        breaker.timed_out(start);
        assert!(breaker.is_open(start));
        assert!(breaker.is_open(start + BREAKER_OPEN_FOR / 2));
        // Past the pause the store is tried again.
        assert!(!breaker.is_open(start + BREAKER_OPEN_FOR));
        // Any answer, even an error, closes it.
        breaker.timed_out(start);
        breaker.answered();
        assert!(!breaker.is_open(start));
        assert_eq!(breaker.timeouts, 0);

        note_store_outcome("test-breaker-store", true, start);
        assert!(!store_breaker_open("test-breaker-store", start));
        for _ in 0..BREAKER_TRIP_TIMEOUTS {
            note_store_outcome("test-breaker-store", true, start);
        }
        assert!(store_breaker_open("test-breaker-store", start));
        note_store_outcome("test-breaker-store", false, start);
        assert!(!store_breaker_open("test-breaker-store", start));
    }

    #[test]
    fn a_rate_limit_pauses_a_store_for_what_it_said_or_a_doubling_default() {
        let start = std::time::Instant::now();
        let mut breaker = StoreBreaker::default();
        // The store said 30 s: paused exactly that long.
        breaker.rate_limited(start, Some(Duration::from_secs(30)));
        assert!(breaker.is_open(start + Duration::from_secs(29)));
        assert!(!breaker.is_open(start + Duration::from_secs(30)));
        // Nothing said: the default, doubling on each repeat, capped.
        let mut breaker = StoreBreaker::default();
        breaker.rate_limited(start, None);
        assert_eq!(breaker.paused_until, Some(start + RATE_LIMIT_FIRST_PAUSE));
        breaker.rate_limited(start, None);
        assert_eq!(
            breaker.paused_until,
            Some(start + RATE_LIMIT_FIRST_PAUSE * 2)
        );
        for _ in 0..12 {
            breaker.rate_limited(start, None);
        }
        assert_eq!(breaker.paused_until, Some(start + RATE_LIMIT_MAX_PAUSE));
        // A store's own long wait is capped too, and an answer clears it.
        breaker.rate_limited(start, Some(Duration::from_secs(3_600)));
        assert_eq!(breaker.paused_until, Some(start + RATE_LIMIT_MAX_PAUSE));
        breaker.answered();
        assert!(!breaker.is_open(start));

        note_store_rate_limit("test-limited-store", Some(Duration::from_secs(5)), start);
        assert!(store_breaker_open("test-limited-store", start));
        assert!(!store_breaker_open(
            "test-limited-store",
            start + Duration::from_secs(5)
        ));
    }

    /// How a [`BatchStore`] answers `purchase_hints`.
    #[derive(Clone, Copy)]
    pub(crate) enum Answer {
        /// One hint per query: list 10.00, member 5.00.
        Priced,
        /// HTTP 429 with a wait of 30 s.
        Limited,
        /// A non-rate-limit failure.
        Broken,
        /// Success with every query marked as not looked up, as a guest
        /// out of its own time budget answers for titles it never tried.
        Untried,
        /// Success with "not sold here" for every query.
        NotSold,
    }

    /// A storefront double that counts its batch calls.
    struct BatchStore {
        /// Store id.
        id: &'static str,
        /// What every batch gets.
        answer: Answer,
        /// `purchase_hints` calls received.
        batches: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        /// Declares exact ASIN lookups.
        by_asin: bool,
        /// What a title search returns as records (none: a bare hint).
        records: Vec<bookclerk_source::PricedListing>,
        /// How long a batch takes to answer.
        delay: Duration,
        /// Which deployed instance it is, when its id has several.
        instance: Option<&'static str>,
    }

    impl BatchStore {
        /// A store answering every batch with `answer`, counting its calls
        /// in `batches`, declaring no identifier lookup and returning no
        /// records.
        fn new(
            id: &'static str,
            answer: Answer,
            batches: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        ) -> Self {
            Self {
                id,
                answer,
                batches,
                by_asin: false,
                records: Vec::new(),
                delay: Duration::ZERO,
                instance: None,
            }
        }
    }

    #[async_trait::async_trait]
    impl bookclerk_source::ContentSource for BatchStore {
        fn id(&self) -> &str {
            self.id
        }

        fn plugin_instance_id(&self) -> Option<&str> {
            self.instance
        }

        fn answers_price_by_asin(&self) -> bool {
            self.by_asin
        }

        async fn purchase_hint_answers(
            &self,
            opts: &[PurchaseHintOpts],
        ) -> bookclerk_source::Result<Vec<PricedAnswer>> {
            tokio::time::sleep(self.delay).await;
            if matches!(self.answer, Answer::Untried) {
                self.batches
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                return Ok(vec![PricedAnswer::untried(); opts.len()]);
            }
            if self.records.is_empty() {
                let hints = self.purchase_hints(opts).await?;
                return Ok(hints.into_iter().map(PricedAnswer::from).collect());
            }
            self.batches
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(opts
                .iter()
                .map(|o| match o.lookup {
                    PriceLookup::Title => PricedAnswer {
                        // The store's own pick is its first hit.
                        hint: self.records.first().map(|r| r.hint.clone()),
                        records: self.records.clone(),
                        incomplete: false,
                    },
                    PriceLookup::Unspecified
                    | PriceLookup::Product
                    | PriceLookup::Isbn
                    | PriceLookup::Asin => PricedAnswer::default(),
                })
                .collect())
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

        async fn purchase_hint(
            &self,
            opts: &PurchaseHintOpts,
        ) -> bookclerk_source::Result<Option<SourcePurchaseHint>> {
            Ok(Some(SourcePurchaseHint {
                product_id: opts.product_id.clone().unwrap_or_default(),
                title: opts.title.clone(),
                ..SourcePurchaseHint::default()
            }))
        }

        async fn purchase_hints(
            &self,
            opts: &[PurchaseHintOpts],
        ) -> bookclerk_source::Result<Vec<Option<SourcePurchaseHint>>> {
            self.batches
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match self.answer {
                Answer::Priced => Ok(opts
                    .iter()
                    .map(|o| {
                        Some(SourcePurchaseHint {
                            product_id: o.product_id.clone().unwrap_or_else(|| "p".into()),
                            title: o.title.clone(),
                            price_cents: Some(500),
                            currency: Some("USD".into()),
                            price_label: Some("$5.00".into()),
                            list_price_cents: Some(1_000),
                            list_price_label: Some("$10.00".into()),
                            member_price_cents: Some(500),
                            member_price_label: Some("$5.00".into()),
                            ..SourcePurchaseHint::default()
                        })
                    })
                    .collect()),
                Answer::Limited => Err(bookclerk_source::SourceError::RateLimited(Some(
                    Duration::from_secs(30),
                ))),
                Answer::Broken => Err(bookclerk_source::SourceError::api("down")),
                Answer::Untried | Answer::NotSold => Ok(vec![None; opts.len()]),
            }
        }
    }

    /// A query whose title is unique to `name`, so tests share no cache row.
    pub(crate) fn batch_query(name: &str, preferred: &[&str]) -> PurchaseHintsQuery {
        PurchaseHintsQuery {
            title: format!("Batch {name}"),
            authors: None,
            asin: None,
            isbn: None,
            candidate_source: None,
            candidate_product_id: None,
            store_editions: Vec::new(),
            region: None,
            preferred_sources: preferred.iter().map(|s| (*s).to_string()).collect(),
        }
    }

    /// A registry of one [`BatchStore`] and the counter of its calls.
    pub(crate) fn one_store(
        id: &'static str,
        answer: Answer,
    ) -> (
        SourceRegistry,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) {
        let batches = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(BatchStore::new(
            id,
            answer,
            std::sync::Arc::clone(&batches),
        )));
        (registry, batches)
    }

    /// A price for a product the listing pool placed in another recording
    /// than the card's is dropped and `best` is picked again; a price for
    /// the card's own recording, or for a product the pool never listed,
    /// stays.
    #[tokio::test]
    async fn prices_for_another_recording_are_dropped() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let hit = |product: &str, kind| bookclerk_source::CatalogHit {
            product_id: product.into(),
            title: "The Sunlit Man".into(),
            is_abridged: Some(false),
            work_kind: bookclerk_source::records::WorkKind::Book,
            expression_kind: kind,
            media_kind: bookclerk_source::records::MediaKind::Audio,
            ..bookclerk_source::CatalogHit::default()
        };
        let now = chrono::Utc::now();
        let narration = crate::pool::catalog_listing(
            "libro",
            "us",
            &hit("L1", bookclerk_source::records::ExpressionKind::Narration),
            now,
        );
        let drama = crate::pool::catalog_listing(
            "chirp",
            "us",
            &hit(
                "G1",
                bookclerk_source::records::ExpressionKind::Dramatisation,
            ),
            now,
        );
        let audible = crate::pool::catalog_listing(
            "audible",
            "us",
            &hit(
                "B0DRAMA",
                bookclerk_source::records::ExpressionKind::Dramatisation,
            ),
            now,
        );
        library
            .record_catalog_listings(&[narration, drama, audible])
            .await
            .unwrap();
        let mut registry = SourceRegistry::new();
        for id in ["libro", "chirp", "audible"] {
            registry.register(std::sync::Arc::new(BatchStore::new(
                id,
                Answer::Priced,
                std::sync::Arc::default(),
            )));
        }
        let priced = |source: &str, product: &str, cents: i64| PurchaseHint {
            source: source.into(),
            product_id: product.into(),
            price_cents: Some(cents),
            ..PurchaseHint::default()
        };
        let query = PurchaseHintsQuery {
            title: "The Sunlit Man".into(),
            candidate_source: Some("libro".into()),
            candidate_product_id: Some("L1".into()),
            ..PurchaseHintsQuery::default()
        };
        let mut response = PurchaseHintsResponse {
            hints: vec![
                priced("libro", "L1", 2_000),
                priced("chirp", "G1", 1_499),
                priced("chirp", "unlisted", 1_800),
            ],
            best: Some(priced("chirp", "G1", 1_499)),
            member_stores: Vec::new(),
            incomplete: false,
            unanswered: Vec::new(),
        };
        retain_card_recording(&library, &registry, &query, &mut response)
            .await
            .unwrap();
        let kept: Vec<&str> = response
            .hints
            .iter()
            .map(|h| h.product_id.as_str())
            .collect();
        assert_eq!(kept, vec!["L1", "unlisted"]);
        assert_eq!(
            response.best.as_ref().map(|b| b.product_id.clone()),
            Some(String::from("unlisted"))
        );

        // A card whose editions the pool does not know keeps every price.
        let unknown = PurchaseHintsQuery {
            title: "The Sunlit Man".into(),
            candidate_source: Some("chirp".into()),
            candidate_product_id: Some("unlisted".into()),
            ..PurchaseHintsQuery::default()
        };
        let mut all = PurchaseHintsResponse {
            hints: vec![priced("chirp", "G1", 1_499), priced("libro", "L1", 2_000)],
            best: None,
            member_stores: Vec::new(),
            incomplete: false,
            unanswered: Vec::new(),
        };
        retain_card_recording(&library, &registry, &unknown, &mut all)
            .await
            .unwrap();
        assert_eq!(all.hints.len(), 2);

        // A card named only by an ASIN is that Audible product: here the
        // pool placed it in a dramatisation, so the narration's price goes.
        let by_asin = PurchaseHintsQuery {
            title: "The Sunlit Man".into(),
            asin: Some("B0DRAMA".into()),
            ..PurchaseHintsQuery::default()
        };
        let mut priced_both = PurchaseHintsResponse {
            hints: vec![priced("libro", "L1", 2_000), priced("chirp", "G1", 1_499)],
            best: None,
            member_stores: Vec::new(),
            incomplete: false,
            unanswered: Vec::new(),
        };
        retain_card_recording(&library, &registry, &by_asin, &mut priced_both)
            .await
            .unwrap();
        let kept: Vec<&str> = priced_both
            .hints
            .iter()
            .map(|h| h.product_id.as_str())
            .collect();
        assert!(!kept.contains(&"L1"), "kept {kept:?}");

        // The batch form checks all three cards with one pool read and
        // keeps exactly what the one-card checks kept.
        let mut linked = by_asin.clone();
        linked.preferred_sources = vec!["libro".into(), "chirp".into()];
        let queries = vec![query.clone(), unknown.clone(), linked];
        let mut batch = vec![
            PurchaseHintsResponse {
                hints: vec![
                    priced("libro", "L1", 2_000),
                    priced("chirp", "G1", 1_499),
                    priced("chirp", "unlisted", 1_800),
                ],
                best: None,
                member_stores: Vec::new(),
                incomplete: false,
                unanswered: Vec::new(),
            },
            PurchaseHintsResponse {
                hints: vec![priced("chirp", "G1", 1_499), priced("libro", "L1", 2_000)],
                best: None,
                member_stores: Vec::new(),
                incomplete: false,
                unanswered: Vec::new(),
            },
            PurchaseHintsResponse {
                hints: vec![priced("libro", "L1", 2_000), priced("chirp", "G1", 1_499)],
                best: None,
                member_stores: vec!["chirp".into(), "libro".into()],
                incomplete: false,
                unanswered: Vec::new(),
            },
        ];
        retain_card_recordings(&library, &registry, &queries, &mut batch)
            .await
            .unwrap();
        let products = |r: &PurchaseHintsResponse| -> Vec<String> {
            r.hints.iter().map(|h| h.product_id.clone()).collect()
        };
        assert_eq!(products(&batch[0]), products(&response));
        assert_eq!(products(&batch[1]), products(&all));
        assert_eq!(products(&batch[2]), products(&priced_both));
        // No store has a hint left, so none is named among the caller's.
        assert!(batch[2].member_stores.is_empty());
    }

    /// A Sunlit Man listing `product` of `kind`, credited like the
    /// narration, with `isbn` when given.
    pub(crate) fn sunlit_record(
        product: &str,
        kind: bookclerk_source::records::ExpressionKind,
        isbn: Option<&str>,
        cents: i64,
    ) -> bookclerk_source::PricedListing {
        use bookclerk_source::records::{credit, CreditRole, Identifier, IdentifierScheme};
        bookclerk_source::PricedListing {
            record: bookclerk_source::CatalogHit {
                product_id: product.into(),
                title: "The Sunlit Man".into(),
                language: Some("en".into()),
                is_abridged: Some(false),
                work_kind: bookclerk_source::records::WorkKind::Book,
                expression_kind: kind,
                media_kind: bookclerk_source::records::MediaKind::Audio,
                credits: [
                    ("Brandon Sanderson", CreditRole::Author),
                    ("William DeMeritt", CreditRole::Narrator),
                ]
                .into_iter()
                .filter_map(|(name, role)| credit(name, role))
                .collect(),
                identifiers: isbn
                    .map(|value| Identifier {
                        scheme: IdentifierScheme::Isbn,
                        value: value.into(),
                        marketplace: None,
                    })
                    .into_iter()
                    .collect(),
                ..bookclerk_source::CatalogHit::default()
            },
            hint: SourcePurchaseHint {
                product_id: product.into(),
                title: Some("The Sunlit Man".into()),
                price_cents: Some(cents),
                currency: Some("USD".into()),
                ..SourcePurchaseHint::default()
            },
        }
    }

    /// Every reason a title-search record is dropped is counted, and the
    /// store's tally is logged once.
    #[test]
    fn dropped_records_are_tallied_by_reason() {
        use bookclerk_source::records::ExpressionKind;
        use std::io::Write;
        use std::sync::{Arc, Mutex};

        struct Buf(Arc<Mutex<Vec<u8>>>);
        impl Write for Buf {
            fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
                self.0.lock().expect("log buf").extend_from_slice(data);
                Ok(data.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let query = PurchaseHintsQuery {
            title: "The Sunlit Man".into(),
            ..PurchaseHintsQuery::default()
        };
        let answer = PricedAnswer {
            hint: None,
            records: vec![
                sunlit_record("SAME", ExpressionKind::Narration, None, 100),
                sunlit_record("OTHER", ExpressionKind::Dramatisation, None, 100),
                sunlit_record("UNPLACED", ExpressionKind::Narration, None, 100),
            ],
            incomplete: false,
        };
        let mut placement = Placement {
            regions: vec![String::from("us")],
            ..Placement::default()
        };
        placement
            .cards
            .insert(0, BTreeSet::from([String::from("expr-narration")]));
        for (product, expression) in [("SAME", "expr-narration"), ("OTHER", "expr-drama")] {
            placement.expressions.insert(
                ListedProduct::new("store-a", "us", product),
                BTreeSet::from([String::from(expression)]),
            );
        }
        // The same product id in another marketplace is another listing:
        // it does not place this card's record.
        placement.expressions.insert(
            ListedProduct::new("store-a", "uk", "UNPLACED"),
            BTreeSet::from([String::from("expr-narration")]),
        );
        let opts = PurchaseHintOpts::default();
        let mut tally = DropTally::default();
        let kept = evaluate_answer(
            "store-a",
            &query,
            &opts,
            &answer,
            Some(placement.view(0, "store-a")),
            &mut tally,
        );
        let kept: Vec<&str> = kept.iter().map(|h| h.product_id.as_str()).collect();
        assert_eq!(kept, vec!["SAME"]);
        assert_eq!((tally.other_recording, tally.record_not_pooled), (1, 1));

        // A card the pool knows nothing of, and a pool that was not read.
        let unknown_card = evaluate_answer(
            "store-a",
            &query,
            &opts,
            &answer,
            Some(placement.view(1, "store-a")),
            &mut tally,
        );
        assert!(unknown_card.is_empty());
        assert_eq!(tally.card_not_pooled, 3);
        let unread = evaluate_answer("store-a", &query, &opts, &answer, None, &mut tally);
        assert!(unread.is_empty());
        assert_eq!(tally.pool_unread, 3);

        tally.returned = 9;
        tally.kept = 1;
        tally.cards_with_drops = 3;
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&bytes);
        let subscriber = tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::DEBUG)
            .with_writer(move || Buf(Arc::clone(&sink)))
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            tracing::callsite::rebuild_interest_cache();
            tally.log("store-a");
            DropTally::default().log("store-quiet");
        });
        let text = String::from_utf8(bytes.lock().expect("log buf").clone()).expect("utf-8 log");
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.contains("card_not_pooled=3"), "{text}");
        assert!(text.contains("pool_unread=3"), "{text}");
    }

    /// A title search's records price a card only with the recording the
    /// card names: by its ISBN without a pool, by the pool's placement with
    /// one. The cheaper dramatisation of the same title never prices it.
    #[tokio::test]
    async fn title_records_price_only_the_cards_recording() {
        use bookclerk_source::records::ExpressionKind;
        let records = vec![
            sunlit_record("D1", ExpressionKind::Dramatisation, None, 500),
            sunlit_record(
                "N1",
                ExpressionKind::Narration,
                Some("9781250890009"),
                1_500,
            ),
        ];
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(BatchStore {
            records,
            ..BatchStore::new("records-a", Answer::Priced, std::sync::Arc::default())
        }));
        let by_isbn = PurchaseHintsQuery {
            title: "Records by ISBN".into(),
            isbn: Some("978-1-250-89000-9".into()),
            ..PurchaseHintsQuery::default()
        };
        let results =
            resolve_purchase_hints_batch(&registry, None, &[by_isbn], StoreWait::AllStores).await;
        let response = results[0].as_ref().unwrap();
        let kept: Vec<&str> = response
            .hints
            .iter()
            .map(|h| h.product_id.as_str())
            .collect();
        assert_eq!(kept, vec!["N1"]);
        assert_eq!(response.best.as_ref().unwrap().price_cents, Some(1_500));
        assert!(!response.incomplete);

        // With a pool: the card is a narration the pool already lists at
        // another store; a record with no shared identifier is kept because
        // the pool places it in that narration, and the dramatisation goes.
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let card = sunlit_record("L1", ExpressionKind::Narration, None, 0);
        library
            .record_catalog_listings(&[crate::pool::catalog_listing(
                "records-libro",
                "us",
                &card.record,
                chrono::Utc::now(),
            )])
            .await
            .unwrap();
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(BatchStore::new(
            "records-libro",
            Answer::Untried,
            std::sync::Arc::default(),
        )));
        registry.register(std::sync::Arc::new(BatchStore {
            records: vec![
                sunlit_record("D2", ExpressionKind::Dramatisation, None, 500),
                sunlit_record("N2", ExpressionKind::Narration, None, 1_400),
            ],
            ..BatchStore::new("records-b", Answer::Priced, std::sync::Arc::default())
        }));
        let by_pool = PurchaseHintsQuery {
            title: "Records by pool".into(),
            candidate_source: Some("records-libro".into()),
            candidate_product_id: Some("L1".into()),
            ..PurchaseHintsQuery::default()
        };
        let without_pool = resolve_purchase_hints_batch(
            &registry,
            None,
            std::slice::from_ref(&by_pool),
            StoreWait::AllStores,
        )
        .await;
        assert!(
            without_pool[0].as_ref().unwrap().hints.is_empty(),
            "no pool and no shared identifier keeps no record"
        );
        // Another title, so the answer above is not read from the cache.
        let by_pool = PurchaseHintsQuery {
            title: "Records by pool, placed".into(),
            ..by_pool
        };
        let results = resolve_purchase_hints_batch(
            &registry,
            Some(&library),
            &[by_pool],
            StoreWait::AllStores,
        )
        .await;
        let kept: Vec<&str> = results[0]
            .as_ref()
            .unwrap()
            .hints
            .iter()
            .map(|h| h.product_id.as_str())
            .collect();
        assert_eq!(kept, vec!["N2"]);
    }

    /// A page of cards is one call per store; member prices only reach a
    /// viewer with an account there; answered queries come from the cache.
    #[tokio::test]
    async fn a_batch_is_one_call_per_store_and_respects_membership() {
        let (registry, batches) = one_store("batch-priced", Answer::Priced);
        let queries = vec![
            batch_query("member", &["batch-priced"]),
            batch_query("stranger", &[]),
        ];
        let results =
            resolve_purchase_hints_batch(&registry, None, &queries, StoreWait::AllStores).await;
        assert_eq!(batches.load(std::sync::atomic::Ordering::SeqCst), 1);
        let member = results[0].as_ref().unwrap().best.clone().unwrap();
        assert_eq!(member.price_cents, Some(500));
        let stranger = results[1].as_ref().unwrap().best.clone().unwrap();
        assert_eq!(stranger.price_cents, Some(1_000));
        assert!(stranger.member_price_cents.is_none());

        let again =
            resolve_purchase_hints_batch(&registry, None, &queries, StoreWait::AllStores).await;
        assert_eq!(batches.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert!(again[0].as_ref().unwrap().best.is_some());
    }

    /// A 429 pauses the store: the next batch does not ask it, and nothing
    /// unanswered is cached.
    #[tokio::test]
    async fn a_rate_limited_store_is_paused_for_the_next_batch() {
        let (registry, batches) = one_store("batch-limited", Answer::Limited);
        let first = vec![batch_query("limited-1", &[])];
        let results =
            resolve_purchase_hints_batch(&registry, None, &first, StoreWait::AllStores).await;
        assert!(results[0].as_ref().unwrap().hints.is_empty());
        assert!(store_breaker_open(
            "batch-limited",
            std::time::Instant::now()
        ));
        let second = vec![batch_query("limited-2", &[])];
        resolve_purchase_hints_batch(&registry, None, &second, StoreWait::AllStores).await;
        assert_eq!(batches.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// Any other failure leaves the card's links and closes the breaker.
    #[tokio::test]
    async fn a_failing_store_leaves_the_trusted_links() {
        let (registry, batches) = one_store("batch-broken", Answer::Broken);
        let mut query = batch_query("broken", &[]);
        query.asin = Some("B000000009".into());
        let results =
            resolve_purchase_hints_batch(&registry, None, &[query.clone()], StoreWait::AllStores)
                .await;
        assert_eq!(batches.load(std::sync::atomic::Ordering::SeqCst), 1);
        let response = results[0].as_ref().unwrap();
        assert_eq!(response.hints[0].source, "audible");
        assert!(response.hints[0].price_cents.is_none());
        assert!(!store_breaker_open(
            "batch-broken",
            std::time::Instant::now()
        ));
    }

    /// A store that did not get to a title leaves it `incomplete`, is named,
    /// and is asked again; one that says it does not sell the title, or
    /// prices it, is not.
    #[tokio::test]
    async fn an_untried_query_is_incomplete_and_asked_again() {
        let (registry, batches) = one_store("batch-untried", Answer::Untried);
        let queries = vec![batch_query("untried", &[])];
        let first =
            resolve_purchase_hints_batch(&registry, None, &queries, StoreWait::AllStores).await;
        assert!(first[0].as_ref().unwrap().incomplete);
        assert_eq!(first[0].as_ref().unwrap().unanswered, ["batch-untried"]);
        let again =
            resolve_purchase_hints_batch(&registry, None, &queries, StoreWait::AllStores).await;
        assert!(again[0].as_ref().unwrap().incomplete);
        assert_eq!(batches.load(std::sync::atomic::Ordering::SeqCst), 2);

        for (id, answer) in [
            ("batch-complete", Answer::Priced),
            ("batch-not-sold", Answer::NotSold),
        ] {
            let (registry, batches) = one_store(id, answer);
            let queries = [batch_query(id, &[])];
            for _ in 0..2 {
                let answered =
                    resolve_purchase_hints_batch(&registry, None, &queries, StoreWait::AllStores)
                        .await;
                assert!(!answered[0].as_ref().unwrap().incomplete, "{id}");
                assert!(answered[0].as_ref().unwrap().unanswered.is_empty(), "{id}");
            }
            assert_eq!(batches.load(std::sync::atomic::Ordering::SeqCst), 1, "{id}");
        }
    }

    /// A page gets the first prices without waiting for a slow store, whose
    /// lookup goes on: the next ask waits for it rather than asking twice,
    /// and a caller that asks once waits for every store.
    #[tokio::test(start_paused = true)]
    async fn the_first_prices_do_not_wait_for_a_slow_store() {
        use std::sync::atomic::Ordering::SeqCst;
        let calls = std::sync::Arc::<std::sync::atomic::AtomicUsize>::default();
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(BatchStore::new(
            "early-quick",
            Answer::Priced,
            std::sync::Arc::default(),
        )));
        registry.register(std::sync::Arc::new(BatchStore {
            delay: Duration::from_secs(6),
            ..BatchStore::new("early-slow", Answer::Priced, calls.clone())
        }));
        let ask = |title: &str, wait: StoreWait| {
            let (registry, query) = (registry.clone(), batch_query(title, &[]));
            async move {
                let started = tokio::time::Instant::now();
                let answer = resolve_purchase_hints(&registry, None, &query, wait)
                    .await
                    .unwrap();
                (answer, started.elapsed())
            }
        };

        let (first, took) = ask("early", StoreWait::FirstPrices).await;
        assert_eq!(took, FIRST_PRICES_WAIT);
        assert_eq!(first.unanswered, ["early-slow"]);
        assert_eq!(first.hints.len(), 1);

        let (second, took) = ask("early", StoreWait::AllStores).await;
        assert!(took < Duration::from_secs(6), "it joined the lookup");
        assert!(!second.incomplete);
        assert_eq!(second.hints.len(), 2);
        assert_eq!(calls.load(SeqCst), 1);

        let (whole, took) = ask("early-whole", StoreWait::AllStores).await;
        assert_eq!(took, Duration::from_secs(6));
        assert!(!whole.incomplete);

        // A page that is left cancels its lookups, and their mark goes too.
        let left = ask("early-left", StoreWait::FirstPrices);
        assert!(tokio::time::timeout(Duration::from_secs(1), left)
            .await
            .is_err());
        let (again, _) = ask("early-left", StoreWait::AllStores).await;
        assert!(!again.incomplete);
    }

    /// Two instances of one store are each asked, and the store has answered
    /// only once both have.
    #[tokio::test]
    async fn each_instance_of_a_store_is_asked() {
        let mut registry = SourceRegistry::new();
        for (instance, answer) in [("i1", Answer::Priced), ("i2", Answer::Untried)] {
            registry.register(std::sync::Arc::new(BatchStore {
                instance: Some(instance),
                ..BatchStore::new("twin", answer, std::sync::Arc::default())
            }));
        }
        let query = batch_query("twin", &[]);
        let answer = resolve_purchase_hints(&registry, None, &query, StoreWait::AllStores)
            .await
            .unwrap();
        assert_eq!(answer.hints.len(), 1);
        assert_eq!(answer.unanswered, ["twin"]);
    }

    /// An offer left out because the pool did not hold the card counts in the
    /// same lookup, once another store's records have put the card there.
    #[tokio::test]
    async fn an_offer_the_pool_could_not_place_yet_is_placed_later() {
        use std::sync::atomic::Ordering::SeqCst;
        let calls = std::sync::Arc::<std::sync::atomic::AtomicUsize>::default();
        use bookclerk_source::records::ExpressionKind;
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(BatchStore {
            records: vec![sunlit_record(
                "CARD",
                ExpressionKind::Narration,
                None,
                2_000,
            )],
            delay: Duration::from_millis(500),
            ..BatchStore::new("place-late", Answer::Priced, std::sync::Arc::default())
        }));
        registry.register(std::sync::Arc::new(BatchStore {
            records: vec![sunlit_record("OFFER", ExpressionKind::Narration, None, 900)],
            ..BatchStore::new("place-early", Answer::Priced, calls.clone())
        }));
        let card = PurchaseHintsQuery {
            candidate_source: Some("place-late".into()),
            candidate_product_id: Some("CARD".into()),
            ..batch_query("placed later", &[])
        };
        let ask = |queries: Vec<PurchaseHintsQuery>| {
            let (registry, library) = (registry.clone(), library.clone());
            async move {
                let wait = StoreWait::AllStores;
                resolve_purchase_hints_batch(&registry, Some(&library), &queries, wait)
                    .await
                    .remove(0)
                    .unwrap()
            }
        };
        let first = ask(vec![card.clone(), batch_query("title only", &[])]).await;
        assert_eq!(first.best.unwrap().price_cents, Some(900));
        assert!(!first.incomplete);
        assert_eq!(calls.load(SeqCst), 1, "the store is not asked twice");

        // The answer placed later is kept like any other.
        let second = ask(vec![card]).await;
        assert_eq!(second.best.unwrap().price_cents, Some(900));
        assert_eq!(calls.load(SeqCst), 1);
    }

    /// A store's price is written to the pool, which answers for the store
    /// once this process has forgotten it, until the price is old: then it
    /// shows while the store is asked again.
    #[tokio::test]
    async fn stored_prices_answer_before_the_stores_are_asked() {
        use std::sync::atomic::Ordering::SeqCst;
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let hit = bookclerk_source::CatalogHit {
            product_id: "CARD".into(),
            title: "The Sunlit Man".into(),
            work_kind: bookclerk_source::records::WorkKind::Book,
            expression_kind: bookclerk_source::records::ExpressionKind::Narration,
            media_kind: bookclerk_source::records::MediaKind::Audio,
            ..Default::default()
        };
        let (registry, calls) = one_store("kept-price", Answer::Priced);
        let plugin_key = registry.get("kept-price").unwrap().plugin_key().to_string();
        let now = chrono::Utc::now();
        let listed = library
            .record_catalog_listings(&[crate::pool::catalog_listing(&plugin_key, "us", &hit, now)])
            .await
            .unwrap()
            .ids[0]
            .clone()
            .unwrap();
        let card = |title: &str| PurchaseHintsQuery {
            candidate_source: Some("kept-price".into()),
            candidate_product_id: Some("CARD".into()),
            ..batch_query(title, &[])
        };
        // Another title each time, so nothing is answered from memory.
        let ask = |title: &str| {
            let (registry, library, card) = (registry.clone(), library.clone(), card(title));
            async move {
                resolve_purchase_hints(&registry, Some(&library), &card, StoreWait::AllStores)
                    .await
                    .unwrap()
            }
        };
        let offer = |cents: i64, hours: i64| bookclerk_library::ListingOffer {
            audience: bookclerk_library::OfferAudience::NonMember,
            price_cents: Some(cents),
            price_label: None,
            currency: Some("USD".into()),
            terms: bookclerk_library::OfferTerms {
                regular_price_cents: Some(9_900),
                ..Default::default()
            },
            observed_at: now - chrono::Duration::hours(hours),
        };
        library
            .record_listing_offers(&[(listed.clone(), offer(777, 3))])
            .await
            .unwrap();

        // Three hours is recent enough for a page of cards, not for one book.
        let page = [card("page one"), card("page two")];
        let page =
            resolve_purchase_hints_batch(&registry, Some(&library), &page, StoreWait::AllStores)
                .await;
        for answer in page {
            let answer = answer.unwrap();
            let best = answer.best.unwrap();
            assert_eq!(best.price_cents, Some(777));
            assert_eq!(best.regular_price_cents, Some(9_900));
            assert!(!answer.incomplete);
        }
        assert_eq!(calls.load(SeqCst), 0, "the store was not asked");

        let alone = ask("alone").await;
        assert_eq!(calls.load(SeqCst), 1);
        let asked = alone.best.unwrap().price_cents;
        assert_ne!(asked, Some(777), "the store's own answer wins");

        // What it said is written in the background, then answers alone.
        let stored = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let record = library
                    .catalog_listings(std::slice::from_ref(&listed))
                    .await
                    .unwrap()
                    .remove(0);
                let offer = record
                    .offer(bookclerk_library::OfferAudience::NonMember)
                    .unwrap();
                if offer.price_cents != Some(777) {
                    return offer.price_cents;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(stored, asked);
        assert_eq!(ask("again").await.best.unwrap().price_cents, asked);
        assert_eq!(calls.load(SeqCst), 1);

        // Both prices are the book's history: everyone's, and a member's for
        // someone with an account there.
        let history = |preferred: &[&str]| {
            let query = PurchaseHintsQuery {
                preferred_sources: preferred.iter().map(ToString::to_string).collect(),
                ..card("history")
            };
            let (registry, library) = (registry.clone(), library.clone());
            async move {
                let mut stores = crate::price_history(&registry, &library, &query)
                    .await
                    .unwrap()
                    .stores;
                assert_eq!(stores.len(), 1);
                stores.remove(0)
            }
        };
        let everyone = history(&[]).await;
        assert_eq!(
            (everyone.source.as_str(), everyone.member),
            ("kept-price", false)
        );
        let prices: Vec<_> = everyone.periods.iter().map(|p| p.price_cents).collect();
        assert_eq!(prices, vec![777, 1_000]);
        assert_eq!(
            everyone.periods[0].regular_price_label.as_deref(),
            Some("$99.00")
        );
        let member = history(&["kept-price"]).await;
        assert!(member.member);
        // Everyone's price until the store named a member's.
        let prices: Vec<_> = member.periods.iter().map(|p| p.price_cents).collect();
        assert_eq!(prices, vec![777, 500]);
        assert_eq!(calls.load(SeqCst), 1, "a history asks no store");
    }

    /// A store that says it no longer sells a product drops the price stored
    /// for it, which would else answer for the store later. One that did not
    /// finish the lookup leaves it.
    #[tokio::test]
    async fn a_product_no_longer_sold_loses_its_stored_price() {
        for (id, answer, kept) in [
            ("sold-out", Answer::NotSold, false),
            ("not-asked", Answer::Untried, true),
        ] {
            let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
                .await
                .unwrap();
            let hit = bookclerk_source::CatalogHit {
                product_id: "CARD".into(),
                title: "The Sunlit Man".into(),
                price_cents: Some(777),
                currency: Some("USD".into()),
                work_kind: bookclerk_source::records::WorkKind::Book,
                expression_kind: bookclerk_source::records::ExpressionKind::Narration,
                media_kind: bookclerk_source::records::MediaKind::Audio,
                ..Default::default()
            };
            let (registry, _) = one_store(id, answer);
            let plugin_key = registry.get(id).unwrap().plugin_key().to_string();
            let quoted = chrono::Utc::now() - chrono::Duration::hours(2);
            let listed = library
                .record_catalog_listings(&[crate::pool::catalog_listing(
                    &plugin_key,
                    "us",
                    &hit,
                    quoted,
                )])
                .await
                .unwrap()
                .ids[0]
                .clone()
                .unwrap();
            let card = PurchaseHintsQuery {
                candidate_source: Some(id.into()),
                candidate_product_id: Some("CARD".into()),
                ..batch_query(id, &[])
            };
            resolve_purchase_hints(&registry, Some(&library), &card, StoreWait::AllStores)
                .await
                .unwrap();
            crate::stored_prices::writes_done().await;
            let offers = library
                .catalog_listings(std::slice::from_ref(&listed))
                .await
                .unwrap()
                .remove(0)
                .offers;
            assert_eq!(!offers.is_empty(), kept, "{id}");
            let history = library
                .price_history(std::slice::from_ref(&listed))
                .await
                .unwrap();
            assert_eq!(history[&listed].len(), 1, "{id}: the history stays");
        }
    }

    /// A store that does not answer leaves an older stored price showing,
    /// and the answer unfinished.
    #[tokio::test]
    async fn an_older_stored_price_shows_when_the_store_fails() {
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let hit = bookclerk_source::CatalogHit {
            product_id: "CARD".into(),
            title: "The Sunlit Man".into(),
            price_cents: Some(777),
            currency: Some("USD".into()),
            work_kind: bookclerk_source::records::WorkKind::Book,
            expression_kind: bookclerk_source::records::ExpressionKind::Narration,
            media_kind: bookclerk_source::records::MediaKind::Audio,
            ..Default::default()
        };
        let (registry, _) = one_store("aging-price", Answer::Broken);
        let plugin_key = registry
            .get("aging-price")
            .unwrap()
            .plugin_key()
            .to_string();
        let quoted = chrono::Utc::now() - chrono::Duration::hours(12);
        library
            .record_catalog_listings(&[crate::pool::catalog_listing(
                &plugin_key,
                "us",
                &hit,
                quoted,
            )])
            .await
            .unwrap();
        let card = PurchaseHintsQuery {
            candidate_source: Some("aging-price".into()),
            candidate_product_id: Some("CARD".into()),
            ..batch_query("aging", &[])
        };
        let answer = resolve_purchase_hints(&registry, Some(&library), &card, StoreWait::AllStores)
            .await
            .unwrap();
        assert!(answer.incomplete);
        let best = answer.best.unwrap();
        assert_eq!(best.price_cents, Some(777));
        assert_eq!(best.priced_at, Some(quoted));
    }

    /// A watched book's answers are kept apart by the work its search results
    /// are compared with, unless it names the store's own product.
    #[test]
    fn a_watched_book_s_answers_are_its_work_s() {
        let (registry, _) = one_store("watched-key", Answer::Priced);
        let store = registry.get("watched-key").unwrap();
        let work = |edition: Option<&str>| WatchedWork {
            work_id: "w".into(),
            edition_id: edition.map(str::to_owned),
        };
        let mut query = batch_query("watched key", &[]);
        let keys = |query: &PurchaseHintsQuery| {
            [None, Some(work(None)), Some(work(Some("drama")))]
                .iter()
                .map(|work| watched_answer_key(store.as_ref(), query, "us", work.as_ref()))
                .collect::<BTreeSet<_>>()
        };
        assert_eq!(keys(&query).len(), 3);
        query.candidate_source = Some("watched-key".into());
        query.candidate_product_id = Some("P1".into());
        let page = store_answer_key(store.as_ref(), &query, "us");
        assert_eq!(keys(&query), BTreeSet::from([page]));
    }

    /// A kept answer stops counting when its sale ends: the store is asked
    /// again.
    #[tokio::test]
    async fn a_kept_answer_whose_sale_ended_is_asked_for_again() {
        use std::sync::atomic::Ordering::SeqCst;
        let (registry, asked) = one_store("ended-sale", Answer::Priced);
        let store = registry.get("ended-sale").unwrap();
        let query = batch_query("ended sale", &[]);
        let key = store_answer_key(store.as_ref(), &query, &query_region(&query));
        let now = chrono::Utc::now();
        let sale = |ends: chrono::DateTime<chrono::Utc>| PurchaseHint {
            source: "ended-sale".into(),
            product_id: "SALE".into(),
            price_cents: Some(1),
            sale_ends_at: Some(ends),
            priced_at: Some(now - chrono::Duration::minutes(5)),
            ..PurchaseHint::default()
        };
        let mut calls = Vec::new();
        for minutes in [1, -1] {
            let ends = now + chrono::Duration::minutes(minutes);
            store_answer_cache().insert(key.clone(), vec![sale(ends)]);
            let answer = resolve_purchase_hints(&registry, None, &query, StoreWait::AllStores)
                .await
                .unwrap();
            let shown = answer.hints.iter().any(|hint| hint.product_id == "SALE");
            calls.push((shown, asked.load(SeqCst)));
        }
        assert_eq!(calls, vec![(true, 0), (false, 1)]);
    }

    /// An offer the pool failed to store leaves its store unanswered and is
    /// not kept, while one that is no valid listing does not.
    #[tokio::test]
    async fn an_offer_the_pool_failed_to_store_is_asked_for_again() {
        use bookclerk_source::records::ExpressionKind;
        let library = bookclerk_db_testkit_store::sqlite::open_store_memory()
            .await
            .unwrap();
        let store: std::sync::Arc<dyn bookclerk_source::ContentSource> = std::sync::Arc::new(
            BatchStore::new("missed", Answer::Priced, std::sync::Arc::default()),
        );
        let mut registry = SourceRegistry::new();
        registry.register(store.clone());
        let named = |title: &str| PurchaseHintsQuery {
            candidate_source: Some("missed".into()),
            candidate_product_id: Some("CARD".into()),
            ..batch_query(title, &[])
        };
        let (first, query) = (named("missed first"), named("missed"));
        let key = store_answer_key(store.as_ref(), &query, "us");
        let batch = std::sync::Arc::new(Batch {
            registry,
            library: Some(library),
            queries: vec![first, query],
            regions: vec!["us".into(), "us".into()],
            works: Vec::new(),
            deadline: tokio::time::Instant::now() + BATCH_DEADLINE,
            additions: std::sync::atomic::AtomicUsize::new(0),
        });
        let answer = |product: &str| PricedAnswer {
            hint: None,
            records: vec![sunlit_record(product, ExpressionKind::Narration, None, 900)],
            incomplete: false,
        };
        let card = StoreAnswers {
            plugin_key: store.plugin_key().to_string(),
            asked: vec![0],
            answers: vec![answer("CARD")],
        };
        let placed = settle_answers(&store, &batch, card, PoolRecords::New).await;
        assert_eq!(placed[0].hints.len(), 1, "the pool holds the card");

        for (unresolved, finished) in [(true, false), (false, true)] {
            let held = UnplacedAnswer {
                source: store.clone(),
                card: 1,
                answer: answer("OFFER"),
                seen: 0,
                unresolved,
            };
            let again = place_again(batch.clone(), vec![held]).await;
            assert!(again[0].hints.is_empty());
            assert_eq!(again[0].finished, finished);
            assert_eq!(store_answer_cache().get(&key).is_some(), finished);
        }
    }

    /// A page that waits for a lookup another page started makes it itself
    /// when that page is left and its lookup is cancelled.
    #[tokio::test(start_paused = true)]
    async fn a_joined_lookup_that_is_cancelled_is_made_again() {
        use std::sync::atomic::Ordering::SeqCst;
        let calls = std::sync::Arc::<std::sync::atomic::AtomicUsize>::default();
        let mut registry = SourceRegistry::new();
        registry.register(std::sync::Arc::new(BatchStore {
            delay: Duration::from_secs(3),
            ..BatchStore::new("left-slow", Answer::Priced, calls.clone())
        }));
        let query = batch_query("left", &[]);
        let started = tokio::time::Instant::now();
        let left = tokio::time::timeout(
            Duration::from_secs(1),
            resolve_purchase_hints(&registry, None, &query, StoreWait::AllStores),
        );
        let stays = resolve_purchase_hints(&registry, None, &query, StoreWait::AllStores);
        // A second one waits for the lookup the first of them makes again.
        let also = resolve_purchase_hints(&registry, None, &query, StoreWait::AllStores);
        let (left, stays, also) = tokio::join!(left, stays, also);
        assert!(!also.unwrap().incomplete);
        assert!(left.is_err());
        let stays = stays.unwrap();
        assert!(!stays.incomplete);
        assert_eq!(stays.hints.len(), 1);
        assert_eq!(calls.load(SeqCst), 1, "only the second lookup ended");
        // One second waiting, then a lookup of three from its start.
        assert_eq!(started.elapsed(), Duration::from_secs(4));
    }

    /// A card one store priced and another has not looked up yet shows the
    /// price it has, stays `incomplete`, and asks only the other store
    /// again; the cheaper price that store then gives is the best one.
    #[tokio::test]
    async fn only_the_store_still_missing_is_asked_again() {
        use std::sync::atomic::Ordering::SeqCst;
        let quick = std::sync::Arc::<std::sync::atomic::AtomicUsize>::default();
        let slow = std::sync::Arc::<std::sync::atomic::AtomicUsize>::default();
        let registry = |late: Answer, records: Vec<bookclerk_source::PricedListing>| {
            let mut registry = SourceRegistry::new();
            registry.register(std::sync::Arc::new(BatchStore::new(
                "mixed-quick",
                Answer::Priced,
                quick.clone(),
            )));
            registry.register(std::sync::Arc::new(BatchStore {
                records,
                ..BatchStore::new("mixed-slow", late, slow.clone())
            }));
            registry
        };
        let query = PurchaseHintsQuery {
            isbn: Some("9781250890009".into()),
            ..batch_query("mixed", &[])
        };
        let ask = |registry: SourceRegistry| {
            let query = query.clone();
            async move {
                resolve_purchase_hints_batch(&registry, None, &[query], StoreWait::AllStores)
                    .await
                    .remove(0)
                    .unwrap()
            }
        };

        let first = ask(registry(Answer::Untried, Vec::new())).await;
        assert_eq!(first.best.unwrap().price_cents, Some(1_000));
        assert!(first.incomplete);
        assert_eq!(first.unanswered, ["mixed-slow"]);

        let cheaper = sunlit_record(
            "C1",
            bookclerk_source::records::ExpressionKind::Narration,
            Some("9781250890009"),
            750,
        );
        let second = ask(registry(Answer::Priced, vec![cheaper])).await;
        assert_eq!((quick.load(SeqCst), slow.load(SeqCst)), (1, 2));
        let best = second.best.unwrap();
        assert_eq!(
            (best.source.as_str(), best.price_cents),
            ("mixed-slow", Some(750))
        );
        assert_eq!(second.hints.len(), 2, "the quick store's price is kept");
        assert!(!second.incomplete);
        assert!(second.unanswered.is_empty());

        // The same card for a patron with an account at the quick store
        // needs no store either: membership only picks between the hints.
        let member = PurchaseHintsQuery {
            preferred_sources: vec!["mixed-quick".into()],
            ..query.clone()
        };
        let stores = registry(Answer::Broken, Vec::new());
        let theirs = resolve_purchase_hints_batch(&stores, None, &[member], StoreWait::AllStores)
            .await
            .remove(0)
            .unwrap();
        assert_eq!((quick.load(SeqCst), slow.load(SeqCst)), (1, 2));
        assert_eq!(theirs.best.unwrap().price_cents, Some(500));
        assert!(!theirs.incomplete);
    }

    /// A single-title lookup honors a pause too.
    #[tokio::test]
    async fn a_paused_store_is_skipped_by_single_lookups() {
        let (registry, _) = one_store("single-paused", Answer::Priced);
        note_store_rate_limit(
            "single-paused",
            Some(Duration::from_secs(60)),
            std::time::Instant::now(),
        );
        let mut hints = Vec::new();
        let opts = PurchaseHintOpts {
            title: Some("Paused".into()),
            with_price: true,
            lookup: PriceLookup::Unspecified,
            region: "us".into(),
            ..PurchaseHintOpts::default()
        };
        append_registry_hints(&registry, &mut hints, &opts, None).await;
        assert!(hints.is_empty());
    }

    #[test]
    fn a_batch_asks_a_store_about_the_product_id_it_already_knows() {
        let query = PurchaseHintsQuery {
            title: "Dune".into(),
            authors: Some("Frank Herbert".into()),
            asin: Some("B002V1OF70".into()),
            isbn: None,
            candidate_source: Some("chirp".into()),
            candidate_product_id: Some("12345".into()),
            store_editions: vec![crate::identity::StoreEdition::new("libro", "9780441172719")],
            region: None,
            preferred_sources: Vec::new(),
        };
        let store = |id| BatchStore::new(id, Answer::Priced, std::sync::Arc::default());
        let chirp = store_query_opts(&query, "us", &store("chirp"));
        assert_eq!(chirp.product_id.as_deref(), Some("12345"));
        assert_eq!(chirp.lookup, PriceLookup::Product);
        assert_eq!(
            store_query_opts(&query, "us", &store("libro"))
                .product_id
                .as_deref(),
            Some("9780441172719")
        );
        // A store with no product for the card searches by title, unless
        // it declared exact lookups by an identifier the card has.
        let audible = store_query_opts(&query, "us", &store("audible"));
        assert!(audible.product_id.is_none());
        assert_eq!(audible.asin.as_deref(), Some("B002V1OF70"));
        assert_eq!(audible.lookup, PriceLookup::Title);
        assert!(audible.with_price);
        let by_asin = BatchStore {
            by_asin: true,
            ..store("audible")
        };
        assert_eq!(
            store_query_opts(&query, "us", &by_asin).lookup,
            PriceLookup::Asin
        );
    }

    #[test]
    fn a_query_no_store_answered_keeps_its_trusted_links_only() {
        let query = PurchaseHintsQuery {
            title: "Dune".into(),
            authors: Some("Frank Herbert".into()),
            asin: Some("B002V1OF70".into()),
            isbn: Some("9780441172719".into()),
            candidate_source: Some("libro".into()),
            candidate_product_id: Some("9780441172719".into()),
            store_editions: vec![
                crate::identity::StoreEdition::new("audible", "B002V1OF70"),
                crate::identity::StoreEdition::new("chirp", "12345"),
            ],
            region: None,
            preferred_sources: Vec::new(),
        };
        let hints = seeded_hints(&query, "us");
        // Only Audible is trusted from an id; Libro and Chirp need a live
        // title match, and nothing was priced.
        let sources: Vec<&str> = hints.iter().map(|h| h.source.as_str()).collect();
        assert_eq!(sources, vec!["audible"]);
        assert!(hints[0].price_cents.is_none());
    }

    #[test]
    fn audible_links_use_the_marketplace_host() {
        for (region, host) in [
            ("us", "audible.com"),
            ("uk", "audible.co.uk"),
            ("ca", "audible.ca"),
            ("au", "audible.com.au"),
            ("fr", "audible.fr"),
            ("de", "audible.de"),
            ("jp", "audible.co.jp"),
            ("it", "audible.it"),
            ("in", "audible.in"),
            ("es", "audible.es"),
            ("br", "audible.com.br"),
        ] {
            assert_eq!(
                audible_hint("b0abc", None, region).url.as_deref(),
                Some(format!("https://www.{host}/pd/B0ABC").as_str()),
                "{region}"
            );
        }
    }

    #[test]
    fn merge_or_push_fills_an_existing_row_and_appends_new_sources() {
        let mut hints = vec![PurchaseHint::link("audible", "B0ABC", None, None)];
        merge_or_push(
            &mut hints,
            PurchaseHint::link(
                "Audible",
                "b0abc",
                Some("Title".into()),
                Some("https://www.audible.com/pd/B0ABC".into()),
            )
            .with_price(1999, "USD", "$19.99"),
        );
        assert_eq!(hints.len(), 1);
        assert_eq!(hints[0].price_cents, Some(1999));
        assert_eq!(hints[0].currency.as_deref(), Some("USD"));
        assert_eq!(hints[0].title.as_deref(), Some("Title"));
        assert_eq!(
            hints[0].url.as_deref(),
            Some("https://www.audible.com/pd/B0ABC")
        );
        merge_or_push(&mut hints, PurchaseHint::link("libro", "978", None, None));
        assert_eq!(hints.len(), 2);
        assert_eq!(hints[1].source, "libro");
    }

    #[test]
    fn money_label_parsing() {
        assert_eq!(parse_money_label_to_cents("$2.99"), Some(299));
        assert_eq!(parse_money_label_to_cents("FREE"), Some(0));
        assert_eq!(parse_money_label_to_cents("12.5"), Some(1250));
        assert_eq!(format_money_label(299, "USD"), "$2.99");
        assert_eq!(format_money_label(0, "USD"), "FREE");
    }

    #[test]
    fn best_hint_prefers_lowest_price() {
        let hints = vec![
            PurchaseHint::link("audible", "A", None, None).with_price(1999, "USD", "$19.99"),
            PurchaseHint::link("chirp", "C", None, None).with_price(299, "USD", "$2.99"),
            PurchaseHint::link("libro", "L", None, None),
        ];
        let best = best_purchase_hint(&hints).unwrap();
        assert_eq!(best.source, "chirp");
        assert_eq!(best.price_cents, Some(299));
    }

    #[test]
    fn best_hint_uses_member_price_on_linked_store() {
        // Libro linked at $14.99 member; Audible unlinked list $31.62 (member $5.99).
        // Non-member Audible is worse than Libro member → Libro wins.
        let hints = vec![
            PurchaseHint::link("audible", "A", None, None)
                .with_dual_price(599, 3162, "USD", "$5.99", "$31.62"),
            PurchaseHint::link("libro", "L", None, None)
                .with_dual_price(1499, 3254, "USD", "$14.99", "$32.54"),
        ];
        let preferred = std::collections::HashSet::from([String::from("libro")]);
        let best = best_purchase_hint_preferring(&hints, &preferred).unwrap();
        assert_eq!(best.source, "libro");
    }

    #[test]
    fn cheaper_nonmember_beats_linked_member() {
        // Libro linked at $14.99 member; Audible unlinked list $9.99 → Audible.
        let hints = vec![
            PurchaseHint::link("audible", "A", None, None)
                .with_dual_price(599, 999, "USD", "$5.99", "$9.99"),
            PurchaseHint::link("libro", "L", None, None)
                .with_dual_price(1499, 3254, "USD", "$14.99", "$32.54"),
        ];
        let preferred = std::collections::HashSet::from([String::from("libro")]);
        let best = best_purchase_hint_preferring(&hints, &preferred).unwrap();
        assert_eq!(best.source, "audible");
        let display = best_hint_for_caller(best, &preferred);
        assert_eq!(display.price_cents, Some(999));
        assert_eq!(display.price_label.as_deref(), Some("$9.99"));
        assert!(display.member_price_cents.is_none());
    }

    #[test]
    fn an_answer_names_the_stores_the_caller_is_a_member_of() {
        let hints = vec![
            PurchaseHint::link("Libro", "L", None, None),
            PurchaseHint::link("audible", "A", None, None),
            PurchaseHint::link("libro", "L2", None, None),
        ];
        let linked = preferred_source_set(&[String::from("LIBRO"), String::from("chirp")]);
        assert_eq!(member_stores(&hints, &linked), vec!["libro"]);
        assert!(member_stores(&hints, &preferred_source_set(&[])).is_empty());
    }

    #[test]
    fn linked_member_beats_other_linked_list() {
        let hints = vec![
            PurchaseHint::link("audible", "A", None, None)
                .with_dual_price(599, 3162, "USD", "$5.99", "$31.62"),
            PurchaseHint::link("libro", "L", None, None)
                .with_dual_price(1499, 3254, "USD", "$14.99", "$32.54"),
        ];
        let preferred =
            std::collections::HashSet::from([String::from("audible"), String::from("libro")]);
        let best = best_purchase_hint_preferring(&hints, &preferred).unwrap();
        assert_eq!(best.source, "audible");
    }

    #[test]
    fn unpriced_linked_does_not_beat_cheaper_foreign() {
        let hints = vec![
            PurchaseHint::link("audible", "A", None, None),
            PurchaseHint::link("chirp", "C", None, None).with_price(299, "USD", "$2.99"),
        ];
        let preferred = std::collections::HashSet::from([String::from("audible")]);
        let best = best_purchase_hint_preferring(&hints, &preferred).unwrap();
        assert_eq!(best.source, "chirp");
    }

    #[test]
    fn no_preferred_compares_as_nonmember() {
        let hints = vec![
            PurchaseHint::link("audible", "A", None, None)
                .with_dual_price(599, 3162, "USD", "$5.99", "$31.62"),
            PurchaseHint::link("chirp", "C", None, None).with_price(2899, "USD", "$28.99"),
        ];
        let preferred = std::collections::HashSet::new();
        let best = best_purchase_hint_preferring(&hints, &preferred).unwrap();
        // Chirp $28.99 < Audible list $31.62
        assert_eq!(best.source, "chirp");
    }

    #[test]
    fn soft_storefronts_are_not_trusted_seeds() {
        assert!(seed_source_is_trusted("audible"));
        assert!(!seed_source_is_trusted("libro"));
        assert!(!seed_source_is_trusted("graphicaudio"));
        assert!(!seed_source_is_trusted("chirp"));
    }

    #[test]
    fn catalog_hint_rejects_unrelated_ga_title() {
        let hint = PurchaseHint::link(
            "graphicaudio",
            "123",
            Some(String::from("Red Rising Saga 1: Red Rising 1 of 2")),
            Some(String::from(
                "https://www.graphicaudio.net/catalog/product/view/id/123",
            )),
        );
        assert!(!catalog_hint_matches_query(
            "Ashes of Man",
            Some("Christopher Ruocchio"),
            &hint
        ));
    }

    #[test]
    fn catalog_hint_keeps_the_same_title() {
        let hint = |title: Option<&str>| {
            PurchaseHint::link("libro", "9780593135204", title.map(String::from), None)
        };
        assert!(catalog_hint_matches_query(
            "Project Hail Mary",
            Some("Andy Weir"),
            &hint(Some("Project Hail Mary"))
        ));
        assert!(!catalog_hint_matches_query(
            "Project Hail Mary",
            None,
            &hint(Some("  "))
        ));
        assert!(!catalog_hint_matches_query(
            "  ",
            None,
            &hint(Some("Project Hail Mary"))
        ));
    }

    #[test]
    fn push_dedupe_keeps_one_row_per_source() {
        let hint = |source: &str, id: &str| PurchaseHint::link(source, id, None, None);
        let mut hints = Vec::new();
        push_dedupe(&mut hints, hint("audible", "B00X"));
        push_dedupe(&mut hints, hint("AUDIBLE", "b00x"));
        push_dedupe(&mut hints, hint("AUDIBLE", "B00Y"));
        push_dedupe(&mut hints, hint("libro", "B00X"));
        let rows: Vec<(&str, &str)> = hints
            .iter()
            .map(|h| (h.source.as_str(), h.product_id.as_str()))
            .collect();
        assert_eq!(rows, [("audible", "B00X"), ("libro", "B00X")]);
    }

    #[test]
    fn a_record_names_a_card_by_isbn_or_asin_alone() {
        use bookclerk_source::records::IdentifierScheme as Scheme;
        let query = PurchaseHintsQuery {
            isbn: Some("978-0-593-13520-4".into()),
            asin: Some("B08G9PRS1K".into()),
            ..PurchaseHintsQuery::default()
        };
        let named = |scheme, value: &str| {
            let record = bookclerk_source::CatalogHit {
                identifiers: vec![bookclerk_source::records::Identifier {
                    scheme,
                    value: value.into(),
                    marketplace: None,
                }],
                ..bookclerk_source::CatalogHit::default()
            };
            record_names_card(&record, &query)
        };
        assert!(named(Scheme::Isbn, "9780593135204"));
        assert!(named(Scheme::Asin, "b08g9prs1k"));
        assert!(!named(Scheme::Isbn, "9780593135211"));
        for scheme in [
            Scheme::OpenLibraryEdition,
            Scheme::OpenLibraryWork,
            Scheme::HardcoverBook,
            Scheme::HardcoverEdition,
            Scheme::CatalogEdition,
            Scheme::CatalogWork,
            Scheme::SourceEdition,
            Scheme::SourceWork,
        ] {
            assert!(!named(scheme, "9780593135204"), "{scheme:?}");
        }
    }
}
