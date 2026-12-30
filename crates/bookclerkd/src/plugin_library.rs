//! What the daemon does for the plugins' `LIBRARY` and `DISCOVER` bindings
//! beyond reading the library's tables: finding books by words, queueing
//! downloads, searching the stores and reading recommendations.
//!
//! The plugin host has checked the plugin's scopes and budget, and what the
//! named patron may see, before a call arrives here
//! ([`bookclerk_plugin_host::LibraryServices`]).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use bookclerk_control_plane::{
    plan_download_request, plan_edition_download, user_may, MemberControl, ScanRequester,
};
use bookclerk_discover::{
    resolve_purchase_hints_batch, resolve_title_sample, retain_card_recordings,
    CatalogSearchFilters, CatalogSearchHit, CatalogSearchPageOpts, CatalogSearchSort,
    CatalogSortDir, FeedWindow, PurchaseHint, PurchaseHintsQuery, PurchaseHintsResponse,
    Recommendation, ShelfSort, StoreEdition, StoreWait, TitleMetaQuery, ROW_LEN,
    TITLE_META_MAX_STORE_EDITIONS,
};
use bookclerk_library::{
    book_summary, is_public_url, JobTrigger, LibraryError, LibraryStore, ListeningIdentifiers,
    WorkPageQuery, WorkScope,
};
use bookclerk_plugin_abi::library::CheckedPage;
use bookclerk_plugin_abi::{
    BookMatch, BookMatches, BookOffer, BookPage, DownloadAskOutcome, MatchBook, MatchQuery,
    PluginError, ShelfInfo, ShelfList, StoreBook, StoreBookPage, StoreListing,
};
use bookclerk_plugin_host::{LibraryServices, PluginDownload};
use bookclerk_source::SourceRegistry;
use sha2::{Digest as _, Sha256};

use crate::api::AppState;
use crate::jobs::{enqueue_acquire, AcquireAsk, AdmitJob};
use crate::library_works::search_words_from;
use crate::taste_match::{listing_text, patron_matches, MatchBook as TasteBook};

/// What a call answers the plugin.
type Answer<T> = Result<T, PluginError>;

/// How long the stores have to answer a search, the wait for the list of
/// stores included: a store's plugin that searches the stores itself could
/// otherwise wait for its own answer.
const STORE_SEARCH_TIMEOUT: Duration = Duration::from_secs(15);

/// How long the stores have to say where matched books are sold and can be
/// heard. Short, as someone waits for the match itself.
const OFFERS_TIMEOUT: Duration = Duration::from_millis(4_500);

/// How much of [`OFFERS_TIMEOUT`] the prices may take; the samples have the
/// rest. Longer than the stores wait for each other once one has a price
/// ([`StoreWait::FirstPrices`]).
const PRICE_TIMEOUT: Duration = Duration::from_millis(3_500);

/// The store region searched, as the web app does when the browser names
/// none.
const STORE_REGION: &str = "us";

/// [`LibraryServices`] of a running daemon.
struct DaemonLibrary {
    /// The daemon, gone while the process shuts down.
    state: Weak<AppState>,
}

/// Lets the plugins' `LIBRARY` and `DISCOVER` bindings use this daemon.
pub fn install(state: &Arc<AppState>) {
    bookclerk_plugin_host::set_library_services(Arc::new(DaemonLibrary {
        state: Arc::downgrade(state),
    }));
}

impl DaemonLibrary {
    /// The daemon.
    ///
    /// # Errors
    ///
    /// `unavailable` while the process shuts down.
    fn state(&self) -> Answer<Arc<AppState>> {
        self.state
            .upgrade()
            .ok_or_else(|| PluginError::unavailable("the library is shutting down"))
    }
}

/// The answer to a plugin for a failure whose cause is only logged.
fn failed(what: &str, err: &dyn std::fmt::Display) -> PluginError {
    tracing::warn!(error = %err, what, "a plugin's library call failed");
    PluginError::unavailable("the library could not answer; try again")
}

/// The answer to a cursor this module did not make.
fn unknown_cursor() -> PluginError {
    PluginError::invalid_cursor("unknown cursor")
}

/// A short digest of what a cursor belongs to.
fn digest_of(what: &str) -> String {
    hex::encode(&Sha256::digest(what.as_bytes())[..8])
}

/// A cursor for position `at` of the entries `what` names.
fn position_cursor(at: usize, what: &str) -> String {
    format!("{at}.{}", digest_of(what))
}

/// Reads a [`position_cursor`]; without a cursor, the start.
///
/// # Errors
///
/// `invalid_cursor` for a malformed one, or one of other entries.
fn position_of(cursor: Option<&str>, what: &str) -> Answer<usize> {
    let (at, digest) = split_position(cursor)?;
    if digest.is_some_and(|digest| digest != digest_of(what)) {
        return Err(unknown_cursor());
    }
    Ok(at)
}

/// Reads a [`position_cursor`] without checking what it belongs to, which
/// the caller does with the digest.
///
/// # Returns
///
/// The position and the digest; the start and `None` without a cursor.
///
/// # Errors
///
/// `invalid_cursor` for a malformed one.
fn split_position(cursor: Option<&str>) -> Answer<(usize, Option<&str>)> {
    let Some(cursor) = cursor else {
        return Ok((0, None));
    };
    let (at, digest) = cursor.split_once('.').ok_or_else(unknown_cursor)?;
    // A position is written as a `u32`, so sums with one never overflow.
    let at: u32 = at.parse().map_err(|_| unknown_cursor())?;
    let at = usize::try_from(at).map_err(|_| unknown_cursor())?;
    Ok((at, Some(digest)))
}

/// A page's limit as a length.
fn length(limit: u32) -> usize {
    usize::try_from(limit).unwrap_or(usize::MAX)
}

/// The plugin key of each deployed store by its id.
fn store_keys(sources: &SourceRegistry, ids: impl Iterator<Item = String>) -> StoreKeys {
    let mut keys = HashMap::new();
    for id in ids {
        if let Some(source) = sources.get(&id) {
            keys.insert(id, source.plugin_key().to_string());
        }
    }
    StoreKeys(keys)
}

/// Plugin keys by store id.
struct StoreKeys(HashMap<String, String>);

impl StoreKeys {
    /// The listings plugins may name a book by, one per store product; those
    /// of a store that is not deployed are left out.
    fn listings<'a>(
        &self,
        products: impl Iterator<Item = (&'a str, &'a str)>,
    ) -> Vec<StoreListing> {
        let mut listings: Vec<StoreListing> = Vec::new();
        for (source, product_id) in products {
            let Some(plugin_key) = self.0.get(source) else {
                continue;
            };
            let listing = StoreListing {
                plugin_key: plugin_key.clone(),
                product_id: product_id.to_owned(),
            };
            if !product_id.is_empty() && !listings.contains(&listing) {
                listings.push(listing);
            }
        }
        listings
    }
}

/// A search hit as plugins see it: without prices and links.
fn hit_book(hit: CatalogSearchHit, keys: &StoreKeys) -> StoreBook {
    let listings = keys.listings(
        hit.store_editions
            .iter()
            .map(|edition| (edition.source.as_str(), edition.product_id.as_str())),
    );
    StoreBook {
        work_id: hit.library_work_id,
        title: hit.title,
        authors: hit.authors,
        narrators: hit.narrators,
        series: hit.series,
        series_position: hit.series_index,
        asin: hit.asin,
        isbn: hit.isbn,
        length_minutes: hit
            .length_minutes
            .and_then(|minutes| u64::try_from(minutes).ok()),
        listings,
    }
}

/// A recommendation as plugins see it: without prices, links, or why it was
/// recommended.
fn recommended_book(item: Recommendation, keys: &StoreKeys) -> StoreBook {
    let listings = keys.listings(
        item.purchase_hints
            .iter()
            .map(|hint| (hint.source.as_str(), hint.product_id.as_str())),
    );
    StoreBook {
        work_id: item.work_id,
        title: item.title,
        authors: item.authors,
        narrators: item.narrators,
        series: item.series,
        series_position: item.series_index,
        asin: item.asin,
        isbn: item.isbn,
        length_minutes: item
            .length_minutes
            .and_then(|minutes| u64::try_from(minutes).ok()),
        listings,
    }
}

#[async_trait]
impl LibraryServices for DaemonLibrary {
    async fn find_books(
        &self,
        library: &LibraryStore,
        query: &str,
        scope: Option<WorkScope>,
        page: CheckedPage<'_>,
    ) -> Answer<BookPage> {
        let state = self.state()?;
        let start = position_of(page.cursor, query)?;
        let filters = WorkPageQuery {
            scope,
            limit: page.limit.into(),
            ..WorkPageQuery::default()
        };
        let (rows, next) = search_words_from(&state, library, query, start, &filters)
            .await
            .map_err(|(status, axum::Json(body))| {
                if status.is_client_error() {
                    PluginError::invalid_params(body.error)
                } else {
                    PluginError::unavailable(body.error)
                }
            })?;
        Ok(BookPage {
            books: rows.into_iter().map(book_summary).collect(),
            cursor: next.map(|at| position_cursor(at, query)),
        })
    }

    async fn request_download(
        &self,
        library: &LibraryStore,
        ask: PluginDownload,
    ) -> Answer<DownloadAskOutcome> {
        let state = self.state()?;
        if let Some(patron) = ask.patron {
            // The patron's own controls, as when they ask in the web app.
            let may = user_may(library, patron, MemberControl::RequestBooks)
                .await
                .map_err(|err| failed("request a download", &err))?;
            if !may {
                return Err(PluginError::forbidden(
                    "the patron may not ask this library for books",
                ));
            }
        }
        let planned = match &ask.book.edition_id {
            Some(edition) => plan_edition_download(library, edition).await,
            None => plan_download_request(library, &ask.book.work_id).await,
        };
        let plan = match planned {
            Ok(plan) => plan,
            Err(LibraryError::Conflict(_)) => return Ok(DownloadAskOutcome::Unchanged),
            Err(LibraryError::NotFound(_)) => {
                return Err(PluginError::forbidden(
                    "no store account of this library can download the book",
                ))
            }
            Err(err) => return Err(failed("request a download", &err)),
        };
        // Recorded first: a download nobody can trace to the plugin must not
        // start.
        let detail = serde_json::json!({
            "edition_id": plan.edition_id,
            "work_id": ask.book.work_id,
            "user_id": ask.patron,
        })
        .to_string();
        library
            .insert_security_audit_event(
                &format!("plugin:{}", ask.plugin_key),
                "plugin_download_requested",
                Some(&detail),
            )
            .await
            .map_err(|err| failed("record a download request", &err))?;
        // The library's own download, paced like any other it starts for
        // someone.
        let admitted = enqueue_acquire(
            Arc::clone(&state),
            ScanRequester::Operator,
            AcquireAsk {
                titles: vec![plan.title],
                paced: true,
                ..AcquireAsk::default()
            },
            JobTrigger::Api,
        )
        .await
        .map_err(|err| failed("request a download", &err))?;
        match admitted.into_iter().next() {
            Some(AdmitJob::Created(_)) => Ok(DownloadAskOutcome::Queued),
            Some(AdmitJob::Duplicate(_)) | None => Ok(DownloadAskOutcome::Unchanged),
            Some(AdmitJob::QueueFull) => Err(PluginError::unavailable("the job queue is full")),
        }
    }

    async fn search_stores(
        &self,
        library: &LibraryStore,
        query: &str,
        scope: Option<WorkScope>,
        page: CheckedPage<'_>,
    ) -> Answer<StoreBookPage> {
        let state = self.state()?;
        let opts = CatalogSearchPageOpts {
            query,
            region: STORE_REGION,
            page_size: length(page.limit),
            cursor: page.cursor,
            sort: CatalogSearchSort::Relevance,
            sort_dir: CatalogSortDir::Desc,
            field: None,
            language: None,
            all_languages: false,
            filters: CatalogSearchFilters::default(),
        };
        // The search would start over, and the plugin read it all again.
        let start = bookclerk_discover::catalog_search_start(&opts).ok_or_else(unknown_cursor)?;
        let search = async {
            let sources = state.sources.read().await;
            let found =
                bookclerk_discover::catalog_search_page_from(&sources, Some(library), opts, start)
                    .await?;
            let ids = found
                .items
                .iter()
                .flat_map(|hit| hit.store_editions.iter().map(|e| e.source.clone()));
            let keys = store_keys(&sources, ids);
            Ok::<_, anyhow::Error>((found, keys))
        };
        let (mut found, keys) = tokio::time::timeout(STORE_SEARCH_TIMEOUT, search)
            .await
            .map_err(|_| PluginError::unavailable("the stores did not answer in time"))?
            .map_err(|err| failed("search the stores", &err))?;
        if let Some(scope) = &scope {
            found.retain_in_scope(scope);
        }
        bookclerk_discover::join_search_library_copies(
            library,
            scope.as_ref(),
            &mut found.items,
            |id| keys.0.get(id).cloned(),
        )
        .await
        .map_err(|err| failed("search the stores", &err))?;
        Ok(StoreBookPage {
            books: found
                .items
                .into_iter()
                .map(|hit| hit_book(hit, &keys))
                .collect(),
            cursor: found.next_cursor,
        })
    }

    async fn shelves(
        &self,
        library: &LibraryStore,
        patron: i64,
        scope: Option<WorkScope>,
    ) -> Answer<ShelfList> {
        let state = self.state()?;
        let (feed, _) = crate::api::read_patron_feed(
            &state,
            library,
            patron,
            &FeedWindow::Rows(ROW_LEN),
            scope.as_ref(),
        )
        .await
        .map_err(|err| failed("read a patron's shelves", &err))?;
        Ok(ShelfList {
            shelves: feed
                .shelves
                .into_iter()
                .map(|shelf| ShelfInfo {
                    shelf_id: shelf.id,
                    title: shelf.title,
                    books: u32::try_from(shelf.total).unwrap_or(u32::MAX),
                })
                .collect(),
        })
    }

    async fn shelf(
        &self,
        library: &LibraryStore,
        patron: i64,
        scope: Option<WorkScope>,
        shelf_id: &str,
        page: CheckedPage<'_>,
    ) -> Answer<StoreBookPage> {
        let state = self.state()?;
        let (offset, digest) = split_position(page.cursor)?;
        let window = FeedWindow::Shelf {
            id: shelf_id.to_owned(),
            sort: ShelfSort::Best,
            offset,
            limit: length(page.limit),
        };
        let (mut feed, order) =
            crate::api::read_patron_feed(&state, library, patron, &window, scope.as_ref())
                .await
                .map_err(|err| failed("read a patron's shelf", &err))?;
        let shelf = feed
            .shelves
            .pop()
            .ok_or_else(|| PluginError::not_found("the patron has no such shelf"))?;
        // A position counts in one order of the shelf; after a new ranking
        // it would repeat some books and skip others.
        let ranked = format!("{shelf_id}\n{}", order.unwrap_or_default());
        if digest.is_some_and(|digest| digest != digest_of(&ranked)) {
            return Err(unknown_cursor());
        }
        let next = offset.saturating_add(shelf.items.len());
        let more = next < shelf.total && !shelf.items.is_empty();
        let mut ids = Vec::new();
        for item in &shelf.items {
            ids.extend(item.purchase_hints.iter().map(|hint| hint.source.clone()));
        }
        let keys = store_keys(&*state.sources.read().await, ids.into_iter());
        Ok(StoreBookPage {
            books: shelf
                .items
                .into_iter()
                .map(|item| recommended_book(item, &keys))
                .collect(),
            cursor: more.then(|| position_cursor(next, &ranked)),
        })
    }

    async fn matches(
        &self,
        library: &LibraryStore,
        patron: i64,
        scope: Option<WorkScope>,
        query: &MatchQuery,
    ) -> Answer<BookMatches> {
        let state = self.state()?;
        let scope = scope.as_ref();
        let held = held_for(library, &query.books, scope)
            .await
            .map_err(|err| failed("find the books of a match", &err))?;
        let books = query
            .books
            .iter()
            .zip(&held)
            .map(|(book, work_id)| TasteBook {
                work_id: work_id.clone(),
                text: listing_text(
                    &book.title,
                    book.authors.as_deref(),
                    book.series.as_deref(),
                    book.genres.as_deref(),
                    book.description.as_deref(),
                ),
            })
            .collect();
        let taste = patron_matches(&state, library, patron, scope, books);
        let (matches, sold) = if query.with_offers {
            tokio::join!(taste, offers(&state, library, patron, &query.books))
        } else {
            (taste.await, Vec::new())
        };
        let mut sold = sold.into_iter();
        Ok(BookMatches {
            books: matches
                .into_iter()
                .zip(held)
                .map(|(percent, held)| {
                    let Sold { offer, sample_url } = sold.next().unwrap_or_default();
                    BookMatch {
                        known: percent.is_some(),
                        percent: percent.map_or(0, |percent| percent.get().into()),
                        held: held.is_some(),
                        offers: offer.into_iter().collect(),
                        sample_url,
                    }
                })
                .collect(),
        })
    }
}

/// The library's work of each book, found by its ASIN or ISBN, when the
/// library holds it and `scope` shows it. A hidden book is answered as one
/// the library does not have.
///
/// # Errors
///
/// Returns the library read error.
async fn held_for(
    library: &LibraryStore,
    books: &[MatchBook],
    scope: Option<&WorkScope>,
) -> Result<Vec<Option<String>>, LibraryError> {
    let named: Vec<ListeningIdentifiers> = books
        .iter()
        .map(|book| ListeningIdentifiers {
            asin: book.asin.clone(),
            isbn: book.isbn.clone(),
        })
        .collect();
    let works: Vec<Option<String>> = library
        .match_listening_items(&named)
        .await?
        .into_iter()
        .map(|found| found.work_id)
        .collect();
    let ids: BTreeSet<String> = works.iter().flatten().cloned().collect();
    let ids: Vec<String> = ids.into_iter().collect();
    let shown: HashSet<String> = library
        .held_works_among(&ids, scope)
        .await?
        .into_iter()
        .map(|row| row.work_id)
        .collect();
    Ok(works
        .into_iter()
        .map(|work| work.filter(|id| shown.contains(id)))
        .collect())
}

/// Where one book is sold and can be heard.
#[derive(Default)]
struct Sold {
    /// The lowest price, when the patron may see it.
    offer: Option<BookOffer>,
    /// A store's audio sample.
    sample_url: Option<String>,
}

/// What a price answered by the stores says to the patron it was asked for.
fn offer_of(best: PurchaseHint, keys: &StoreKeys) -> Option<BookOffer> {
    Some(BookOffer {
        plugin_key: keys.0.get(&best.source)?.clone(),
        price_cents: u32::try_from(best.price_cents?).ok()?,
        currency: best.currency?,
        url: best.url.filter(|url| is_public_url(url)),
    })
}

/// Asks the stores where each of `books` is sold and can be heard, within
/// [`OFFERS_TIMEOUT`]. Whatever does not answer in time is left out, since the
/// matches are worth having without it; a price that comes later is kept for
/// the next ask.
///
/// A price is what `patron` pays: the member price only at a store they have
/// an account of. Without their right to see prices none is answered.
async fn offers(
    state: &AppState,
    library: &LibraryStore,
    patron: i64,
    books: &[MatchBook],
) -> Vec<Sold> {
    let started = tokio::time::Instant::now();
    let queries: Vec<PurchaseHintsQuery> = {
        let stores = linked_stores(library, patron).await;
        let query = |book: &MatchBook| PurchaseHintsQuery {
            title: book.title.clone(),
            authors: book.authors.clone(),
            asin: book.asin.clone(),
            isbn: book.isbn.clone(),
            candidate_source: None,
            candidate_product_id: None,
            store_editions: Vec::new(),
            region: Some(STORE_REGION.to_owned()),
            preferred_sources: stores.clone(),
        };
        books.iter().map(query).collect()
    };
    // Closed when it cannot be read: a price is then not shown.
    let sees_prices = user_may(library, patron, MemberControl::SeePrices)
        .await
        .unwrap_or(false);
    // A copy, so that a slow store never keeps a plugin change waiting.
    let sources = state.sources.read().await.clone();
    // A task of its own, which goes on when the time here is up.
    let asked = bookclerk_config::task::spawn({
        let (sources, library, queries) = (sources.clone(), library.clone(), queries.clone());
        async move {
            let wait = StoreWait::FirstPrices;
            resolve_purchase_hints_batch(&sources, Some(&library), &queries, wait).await
        }
    });
    let prices = async {
        let answers = asked.await?;
        let mut found: Vec<PurchaseHintsResponse> =
            answers.into_iter().map(Result::unwrap_or_default).collect();
        // Unchecked, a price may be another recording's.
        retain_card_recordings(library, &sources, &queries, &mut found).await?;
        let ids = found
            .iter()
            .flat_map(|answer| answer.hints.iter().map(|hint| hint.source.clone()));
        let keys = store_keys(&sources, ids);
        Ok::<_, anyhow::Error>((found, keys))
    };
    let (found, keys) = match tokio::time::timeout_at(started + PRICE_TIMEOUT, prices).await {
        Ok(Ok(answered)) => answered,
        Ok(Err(err)) => {
            tracing::warn!(error = %err, "the prices of matched books could not be checked");
            (Vec::new(), StoreKeys(HashMap::new()))
        }
        Err(_) => (Vec::new(), StoreKeys(HashMap::new())),
    };
    let mut found = found.into_iter();
    let lookups = books.iter().map(|book| {
        let answer = found.next().unwrap_or_default();
        let (keys, sources) = (&keys, &sources);
        async move {
            let query = sample_query(book, &answer.hints);
            let sample = resolve_title_sample(&query, sources, is_public_url);
            let sample = tokio::time::timeout_at(started + OFFERS_TIMEOUT, sample).await;
            Sold {
                offer: answer
                    .best
                    .filter(|_| sees_prices)
                    .and_then(|best| offer_of(best, keys)),
                // It was checked without the space around it.
                sample_url: sample.ok().flatten().map(|url| url.trim().to_owned()),
            }
        }
    });
    futures::future::join_all(lookups).await
}

/// How a store is asked for a sample of `book`: as each product it was found
/// to be sold as, else by its ISBN.
fn sample_query(book: &MatchBook, sold: &[PurchaseHint]) -> TitleMetaQuery {
    TitleMetaQuery {
        title: book.title.clone(),
        authors: book.authors.clone(),
        asin: book.asin.clone(),
        isbn: book.isbn.clone(),
        narrators: None,
        length_minutes: None,
        region: STORE_REGION.to_owned(),
        store_editions: sold
            .iter()
            .take(TITLE_META_MAX_STORE_EDITIONS)
            .map(|hint| StoreEdition {
                source: hint.source.clone(),
                product_id: hint.product_id.clone(),
            })
            .collect(),
    }
}

/// The stores `patron` has an account at through any of their identities,
/// whose member prices are theirs; none when that cannot be read.
async fn linked_stores(library: &LibraryStore, patron: i64) -> Vec<String> {
    let read = async {
        let mut links = Vec::new();
        for identity in library.list_portal_identities_for_user(patron).await? {
            links.extend(library.list_account_links(identity.id).await?);
        }
        Ok::<_, LibraryError>(links)
    };
    match read.await {
        Ok(links) => {
            let stores: BTreeSet<String> = links
                .into_iter()
                .map(|link| link.source.to_ascii_lowercase())
                .collect();
            stores.into_iter().collect()
        }
        Err(err) => {
            tracing::warn!(error = %err, "a patron's store accounts could not be read");
            Vec::new()
        }
    }
}

#[cfg(test)]
#[path = "plugin_library_tests.rs"]
mod tests;
