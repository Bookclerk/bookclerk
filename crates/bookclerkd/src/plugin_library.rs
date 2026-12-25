//! What the daemon does for the plugins' `LIBRARY` and `DISCOVER` bindings
//! beyond reading the library's tables: finding books by words, queueing
//! downloads, searching the stores and reading recommendations.
//!
//! The plugin host has checked the plugin's scopes and budget, and what the
//! named patron may see, before a call arrives here
//! ([`bookclerk_plugin_host::LibraryServices`]).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use bookclerk_control_plane::{
    plan_download_request, plan_edition_download, user_may, MemberControl, ScanRequester,
};
use bookclerk_discover::{
    CatalogSearchFilters, CatalogSearchHit, CatalogSearchPageOpts, CatalogSearchSort,
    CatalogSortDir, FeedWindow, Recommendation, ShelfSort, ROW_LEN,
};
use bookclerk_library::{
    book_summary, JobTrigger, LibraryError, LibraryStore, WorkPageQuery, WorkScope,
};
use bookclerk_plugin_abi::library::CheckedPage;
use bookclerk_plugin_abi::{
    BookPage, DownloadAskOutcome, PluginError, ShelfInfo, ShelfList, StoreBook, StoreBookPage,
    StoreListing,
};
use bookclerk_plugin_host::{LibraryServices, PluginDownload};
use bookclerk_source::SourceRegistry;
use sha2::{Digest as _, Sha256};

use crate::api::AppState;
use crate::jobs::{enqueue_acquire, AcquireAsk, AdmitJob};
use crate::library_works::search_words_from;

/// What a call answers the plugin.
type Answer<T> = Result<T, PluginError>;

/// How long the stores have to answer a search, the wait for the list of
/// stores included: a store's plugin that searches the stores itself could
/// otherwise wait for its own answer.
const STORE_SEARCH_TIMEOUT: Duration = Duration::from_secs(15);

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
        let job_id = match admitted.into_iter().next() {
            Some(AdmitJob::Created(job_id)) => job_id,
            Some(AdmitJob::Duplicate(_)) | None => return Ok(DownloadAskOutcome::Unchanged),
            Some(AdmitJob::QueueFull) => {
                return Err(PluginError::unavailable("the job queue is full"))
            }
        };
        let detail = serde_json::json!({
            "job_id": job_id,
            "edition_id": plan.edition_id,
            "work_id": ask.book.work_id,
            "user_id": ask.patron,
        })
        .to_string();
        let actor = format!("plugin:{}", ask.plugin_key);
        if let Err(err) = library
            .insert_security_audit_event(&actor, "download_request_queued", Some(&detail))
            .await
        {
            tracing::warn!(error = %err, "a plugin's download was not recorded");
        }
        Ok(DownloadAskOutcome::Queued)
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
        if !bookclerk_discover::catalog_search_continues(&opts) {
            return Err(unknown_cursor());
        }
        let search = async {
            let sources = state.sources.read().await;
            let found =
                bookclerk_discover::catalog_search_page(&sources, Some(library), opts).await?;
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
        bookclerk_discover::join_search_library_copies(library, &mut found.items, |id| {
            keys.0.get(id).cloned()
        })
        .await
        .map_err(|err| failed("search the stores", &err))?;
        if scope.is_some() {
            // The library may know more of a book than its listing says, and
            // hide it for that: then it is a book the library does not have.
            let held: Vec<String> = found
                .items
                .iter()
                .filter_map(|hit| hit.library_work_id.clone())
                .collect();
            let shown: HashSet<String> = library
                .held_works_among(&held, scope.as_ref())
                .await
                .map_err(|err| failed("search the stores", &err))?
                .into_iter()
                .map(|row| row.work_id)
                .collect();
            for hit in &mut found.items {
                hit.library_work_id.take_if(|id| !shown.contains(id));
            }
        }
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
}

#[cfg(test)]
#[path = "plugin_library_tests.rs"]
mod tests;
