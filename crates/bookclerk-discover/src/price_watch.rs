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

use bookclerk_library::LibraryStore;
use bookclerk_source::SourceRegistry;

use crate::error::Result;
use crate::purchase::{
    query_region, store_breaker_open, stored_card, watch_store, PurchaseHintsQuery,
};
use crate::stored_prices::StoredPrices;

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

/// A book whose prices are watched.
#[derive(Debug, Clone)]
pub struct WatchCard {
    /// Names the book in the store's record of what it was asked.
    pub key: String,
    /// The book, as for a price lookup.
    pub query: PurchaseHintsQuery,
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
        .price_watches_since(plugin_key, now - Duration::days(1))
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
    let stored = StoredPrices::read(
        library,
        cards
            .iter()
            .map(|card| stored_card(registry, &card.query, &query_region(&card.query)))
            .enumerate()
            .collect(),
    )
    .await?;
    let passes = stores(registry).into_iter().map(|source| {
        let stored = &stored;
        async move {
            let mut report = WatchReport::default();
            let key = source.plugin_key().to_string();
            let budget = budget_left(library, &key, now).await?;
            let mut ask = Vec::new();
            for (index, card) in due_at(library, &key, cards, now).await? {
                // Everyone's price, or a member's where the store named no
                // other: either says the store answered today.
                let price = stored.price_of(index, source.id(), &key, true, PRICED_TODAY, now);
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
                asked += chunk.len();
                let queries = chunk.iter().map(|card| card.query.clone()).collect();
                let sold: BTreeMap<usize, bool> =
                    watch_store(source.clone(), registry, library, queries)
                        .await
                        .into_iter()
                        .map(|answer| (answer.card, answer.sold))
                        .collect();
                // Also the ones it did not answer about: they count against
                // the day's budget, or a slow store would be asked without
                // end.
                let answers: Vec<(String, Option<bool>)> = chunk
                    .iter()
                    .enumerate()
                    .map(|(index, card)| (card.key.clone(), sold.get(&index).copied()))
                    .collect();
                library
                    .record_price_watches(&key, &answers, Utc::now())
                    .await?;
                report.answered += sold.len();
                if sold.is_empty() {
                    // The store is down; the rest would wait for it in vain.
                    break;
                }
            }
            report.unanswered = asked.saturating_sub(report.answered);
            Ok::<_, crate::error::DiscoverError>(report)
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
