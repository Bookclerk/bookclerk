//! Asking the stores what wished and recommended books cost while nobody
//! looks (`docs/adr/store-prices.md`), so a sale is noticed.
//!
//! Each store is asked about a book on a schedule of its own: an open wish
//! daily, a recommendation every three days, and a book the store does not
//! sell weekly. No store is asked about more than [`WATCH_DAILY_BUDGET`]
//! books a day, wishes first and each time those it was not asked about for
//! longest, and one that asked to slow down is left alone.

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Duration, Utc};

use futures::future::BoxFuture;

use bookclerk_library::store_support::leases::{
    acquire_lease, release_lease, renew_lease, LibraryLease,
};
use bookclerk_library::{LibraryStore, ListedProduct, WatchedAnswer};
use bookclerk_source::SourceRegistry;

use crate::error::Result;
use crate::purchase::{
    product_at, query_region, store_breaker_open, stored_card, watch_store, PurchaseHint,
    PurchaseHintsQuery, WatchedWork,
};
use crate::stored_prices::StoredPrices;
use crate::wish_pool::{pool_wish_editions, MAX_WISH_EDITIONS};

/// Most books one store is asked about in a day.
pub const WATCH_DAILY_BUDGET: u64 = 200;

/// Books asked about in one lookup, as many as a page of cards.
const WATCH_CHUNK: usize = 24;

/// How often a wished book is priced. A little under a day, so the pass that
/// runs at the same time each day finds it due.
pub const WISH_EVERY: Duration = Duration::hours(20);

/// How often a recommended book is priced.
pub const RECOMMENDATION_EVERY: Duration = Duration::hours(68);

/// How often a store that does not sell a book is asked again.
const UNSOLD_EVERY: Duration = Duration::hours(164);

/// A stored price this young counts as asked today, whoever asked.
const PRICED_TODAY: Duration = Duration::hours(20);

/// How long a node that stopped in the middle of asking a store keeps the
/// others from it; renewed before each lookup, which takes seconds.
const STORE_LEASE: std::time::Duration = std::time::Duration::from_secs(300);

/// A book whose prices are watched.
#[derive(Debug, Clone)]
pub struct WatchCard {
    /// Names the book in the store's record of what it was asked.
    pub key: String,
    /// The book, as for a price lookup.
    pub query: PurchaseHintsQuery,
    /// What the library knows the book as: its listings count beside those of
    /// the products it names, and a store's search results are compared with
    /// it. `None` when only a product or an identifier says which recording
    /// it is.
    pub work: Option<WatchedWork>,
    /// How often a store that sells it is asked.
    pub every: Duration,
}

/// What one pass over the stores did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WatchReport {
    /// Books stores answered about.
    pub answered: usize,
    /// Books with a price from today already, so no store was asked.
    pub fresh: usize,
    /// Books stores did not answer about in time; they are asked again when
    /// they are next due.
    pub unanswered: usize,
}

/// The cards one store is due to be asked about: those priced more often
/// first (wishes before recommendations), and among them the ones it was
/// never asked about, then the ones it was asked about longest ago. So with
/// more books than a day's budget each still gets its turn.
///
/// # Errors
///
/// Returns the library read error.
async fn due_at<'a>(
    library: &LibraryStore,
    plugin_key: &str,
    cards: &'a [WatchCard],
    now: DateTime<Utc>,
) -> Result<Vec<(usize, &'a WatchCard)>> {
    let keys: Vec<String> = cards.iter().map(|card| card.key.clone()).collect();
    let watches = library.price_watches(plugin_key, &keys).await?;
    let mut due: Vec<(usize, &WatchCard)> = cards
        .iter()
        .enumerate()
        .filter(|(_, card)| {
            watches.get(&card.key).is_none_or(|watch| {
                let every = if watch.sold {
                    card.every
                } else {
                    UNSOLD_EVERY.max(card.every)
                };
                watch.asked_at + every <= now
            })
        })
        .collect();
    due.sort_by_key(|(_, card)| {
        let asked = watches.get(&card.key).map(|watch| watch.asked_at);
        (card.every, asked)
    });
    Ok(due)
}

/// How many books a store may still be asked about today.
///
/// # Errors
///
/// Returns the library read error.
async fn budget_left(
    library: &LibraryStore,
    plugin_key: &str,
    now: DateTime<Utc>,
) -> Result<usize> {
    let used = library
        .price_asks_since(plugin_key, now - Duration::days(1))
        .await?;
    Ok(usize::try_from(WATCH_DAILY_BUDGET.saturating_sub(used)).unwrap_or(0))
}

/// The stores of `registry`, each once: two instances of one store sell the
/// same books at the same prices.
fn stores(registry: &SourceRegistry) -> Vec<std::sync::Arc<dyn bookclerk_source::ContentSource>> {
    let mut seen = BTreeSet::new();
    registry
        .all()
        .into_iter()
        .filter(|source| seen.insert(source.plugin_key().to_string()))
        .collect()
}

/// Whether any store of `registry` is due to be asked about one of `cards`.
///
/// # Arguments
///
/// * `registry` - The stores deployed here.
/// * `library` - Knows when each was asked.
/// * `cards` - The watched books.
/// * `now` - The time.
///
/// # Errors
///
/// Returns the library read error.
pub async fn due_cards(
    registry: &SourceRegistry,
    library: &LibraryStore,
    cards: &[WatchCard],
    now: DateTime<Utc>,
) -> Result<bool> {
    for source in stores(registry) {
        let key = source.plugin_key();
        if budget_left(library, key, now).await? > 0
            && !due_at(library, key, cards, now).await?.is_empty()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A watched book as [`watched_prices`] reads it.
pub(crate) struct WatchedBook<'a> {
    /// [`WatchCard::key`].
    pub key: &'a str,
    /// The book, as for a price lookup.
    pub query: &'a PurchaseHintsQuery,
    /// [`WatchCard::work`].
    pub work: Option<&'a WatchedWork>,
}

/// The stored prices of watched books. A
/// product a store named when it was asked about the book
/// ([`LibraryStore::watched_products`]) also says which recording it is, so a
/// book that no store sold when it was wished for is priced once one does.
///
/// # Errors
///
/// Returns the library read error.
pub(crate) async fn watched_prices(
    registry: &SourceRegistry,
    library: &LibraryStore,
    books: Vec<WatchedBook<'_>>,
) -> Result<StoredPrices> {
    let keys: Vec<String> = books
        .iter()
        .map(|book| book.key)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(str::to_owned)
        .collect();
    let found = library.watched_products(&keys).await?;
    let known: Vec<(String, Option<String>)> = books
        .iter()
        .filter_map(|book| book.work)
        .map(|work| (work.work_id.clone(), work.edition_id.clone()))
        .collect();
    // One answer per book that has a work, in their order.
    let mut recordings = library.watched_recordings(&known).await?.into_iter();
    let cards = books
        .into_iter()
        .map(|WatchedBook { key, query, work }| {
            let region = query_region(query);
            let mut card = stored_card(registry, query, &region);
            card.found = found
                .get(key)
                .into_iter()
                .flatten()
                .map(|(store, product)| ListedProduct::new(store.clone(), &region, product))
                .collect();
            card.recordings = work.and_then(|_| recordings.next()).unwrap_or_default();
            card
        })
        .enumerate()
        .collect();
    StoredPrices::read(library, cards).await
}

/// Lists in the pool what the store `source` named for books that name no
/// product there, where the pool lacks it: only a listed product keeps
/// prices.
///
/// # Arguments
///
/// * `registry` - The stores.
/// * `library` - Holds the pool.
/// * `source` - The store.
/// * `found` - What it named, with the marketplace it was asked in.
///
/// # Errors
///
/// Returns the library read error. A product the store tells nothing about
/// is left out, and tried again when its book is next due.
async fn list_found(
    registry: &SourceRegistry,
    library: &LibraryStore,
    source: &dyn bookclerk_source::ContentSource,
    found: Vec<(String, PurchaseHint)>,
) -> Result<()> {
    let product = |region: &str, hint: &PurchaseHint| {
        ListedProduct::new(source.plugin_key(), region, &hint.product_id)
    };
    let named: Vec<ListedProduct> = found
        .iter()
        .map(|(region, hint)| product(region, hint))
        .collect();
    let listed = library.listing_expressions(&named).await?;
    let mut missing: BTreeMap<String, Vec<PurchaseHint>> = BTreeMap::new();
    for (region, hint) in found {
        if !listed.contains_key(&product(&region, &hint)) {
            missing.entry(region).or_default().push(hint);
        }
    }
    for (region, hints) in missing {
        for part in hints.chunks(MAX_WISH_EDITIONS) {
            let editions: Vec<(String, String)> = part
                .iter()
                .map(|hint| (source.id().to_owned(), hint.product_id.clone()))
                .collect();
            pool_wish_editions(library, registry, &editions, part, &region).await;
        }
    }
    Ok(())
}

/// What one store's pass of [`watch_prices`] works with.
struct Asking<'p> {
    /// The stores deployed here.
    registry: &'p SourceRegistry,
    /// Keeps the prices, and when each store was asked.
    library: &'p LibraryStore,
    /// The prices stored before the pass.
    stored: &'p StoredPrices,
    /// The store.
    source: std::sync::Arc<dyn bookclerk_source::ContentSource>,
    /// Its PluginKey.
    key: &'p str,
    /// The watched books.
    cards: &'p [WatchCard],
    /// The time the pass began.
    now: DateTime<Utc>,
}

/// Asks one store about the books that are due there, while this node holds
/// the store's `lease`.
///
/// # Errors
///
/// Returns the library error.
async fn watch_one_store<'a>(
    asking: Asking<'_>,
    mut lease: LibraryLease,
    cancelled: &(dyn Fn() -> BoxFuture<'a, bool> + Sync),
) -> Result<WatchReport> {
    let Asking {
        registry,
        library,
        stored,
        source,
        key,
        cards,
        now,
    } = asking;
    let mut report = WatchReport::default();
    let budget = budget_left(library, key, now).await?;
    let mut ask = Vec::new();
    for (index, card) in due_at(library, key, cards, now).await? {
        // Everyone's price, or a member's where the store named no
        // other: either says the store answered today.
        let price = stored.price_of(index, source.id(), key, true, PRICED_TODAY, now);
        if price.is_some_and(|price| price.fresh) {
            // Not asked, so it costs nothing of the day's budget. It
            // stays due, and is asked about once this price is old.
            report.fresh += 1;
        } else if ask.len() < budget {
            ask.push(card);
        }
    }
    let mut asked = 0;
    for chunk in ask.chunks(WATCH_CHUNK) {
        if cancelled().await || store_breaker_open(source.id(), std::time::Instant::now()) {
            break;
        }
        // Another node may ask by now if this one was held up for long.
        let Some(held) = renew_lease(library, &lease, STORE_LEASE).await? else {
            break;
        };
        lease = held;
        asked += chunk.len();
        let queries = chunk
            .iter()
            .map(|card| (card.query.clone(), card.work.clone()))
            .collect();
        let mut sold: BTreeMap<usize, bool> = BTreeMap::new();
        let mut named: BTreeMap<usize, String> = BTreeMap::new();
        let mut found = Vec::new();
        for answer in watch_store(source.clone(), registry, library, queries).await {
            sold.insert(answer.card, answer.sold);
            let Some((card, hint)) = chunk.get(answer.card).zip(answer.hint) else {
                continue;
            };
            let asked = product_at(&card.query, source.id());
            // Also for a book that names the product itself: another
            // patron's wish for the same recording may not. A product
            // the store names in its place may be another recording.
            // Either may have no listing yet to keep its price at.
            if asked
                .as_ref()
                .is_none_or(|asked| asked.trim().eq_ignore_ascii_case(hint.product_id.trim()))
            {
                named.insert(answer.card, hint.product_id.clone());
                found.push((query_region(&card.query), hint));
            }
        }
        list_found(registry, library, source.as_ref(), found).await?;
        // Also the ones it did not answer about: they count against
        // the day's budget, or a slow store would be asked without
        // end.
        let answers: Vec<WatchedAnswer> = chunk
            .iter()
            .enumerate()
            .map(|(index, card)| WatchedAnswer {
                card_key: card.key.clone(),
                sold: sold.get(&index).copied(),
                product_id: named.remove(&index),
            })
            .collect();
        library
            .record_price_watches(key, &answers, Utc::now())
            .await?;
        report.answered += sold.len();
        if sold.is_empty() {
            // The store is down; the rest would wait for it in vain.
            break;
        }
    }
    report.unanswered = asked.saturating_sub(report.answered);
    Ok(report)
}

/// Asks the stores about the watched books that are due, and waits until
/// the prices they gave are kept.
///
/// # Arguments
///
/// * `registry` - The stores deployed here.
/// * `library` - Keeps the prices, and when each store was asked.
/// * `cards` - The watched books.
/// * `cancelled` - Whether to stop, asked before each lookup.
/// * `now` - The time.
///
/// # Errors
///
/// Returns the library error; a store that fails is no error, and is asked
/// about the same books again when they are next due.
pub async fn watch_prices<'a>(
    registry: &SourceRegistry,
    library: &LibraryStore,
    cards: &[WatchCard],
    cancelled: &(dyn Fn() -> BoxFuture<'a, bool> + Sync),
    now: DateTime<Utc>,
) -> Result<WatchReport> {
    let books = cards
        .iter()
        .map(|card| WatchedBook {
            key: &card.key,
            query: &card.query,
            work: card.work.as_ref(),
        })
        .collect();
    let stored = watched_prices(registry, library, books).await?;
    let passes = stores(registry).into_iter().map(|source| {
        let stored = &stored;
        async move {
            let key = source.plugin_key().to_string();
            // One node at a time: two that sell from the same store would
            // each spend the day's budget on the same books.
            let name = format!("price_watch.{key}");
            let holder = uuid::Uuid::new_v4().to_string();
            let Some(lease) = acquire_lease(library, &name, &holder, STORE_LEASE).await? else {
                return Ok(WatchReport::default());
            };
            let asking = Asking {
                registry,
                library,
                stored,
                source,
                key: &key,
                cards,
                now,
            };
            let report = watch_one_store(asking, lease.clone(), cancelled).await;
            // The token stays the same however often the lease was renewed.
            if let Err(err) = release_lease(library, &lease).await {
                tracing::warn!(store = %key, error = %err, "a price watch lease was not released");
            }
            report
        }
    });
    let mut total = WatchReport::default();
    for report in futures::future::join_all(passes).await {
        let report = report?;
        total.answered += report.answered;
        total.fresh += report.fresh;
        total.unanswered += report.unanswered;
    }
    crate::stored_prices::writes_done().await;
    Ok(total)
}

#[cfg(test)]
#[path = "price_watch_tests.rs"]
mod tests;
