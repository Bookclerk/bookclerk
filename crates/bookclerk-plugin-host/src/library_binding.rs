//! Host-served `LIBRARY` and `DISCOVER` bindings: what the library has, and
//! what the stores and a patron's recommendations hold
//! (`docs/adr/plugin-library-bindings.md`).
//!
//! The operator's approved scopes alone decide what a call may do, as for
//! `ACTIVITY` ([`crate::activity_binding`]). A lookup made for a patron
//! shows only what that patron may see; one made for nobody shows the whole
//! library, which is what the operator approved.
//!
//! The library's own tables answer most calls. Finding books by words,
//! queueing a download, searching the stores and reading recommendations
//! need the running host, which installs them as [`LibraryServices`].
//!
//! Calls are counted before any work, per session
//! ([`LIBRARY_CALLS_PER_MINUTE`], [`DISCOVER_CALLS_PER_MINUTE`]).

use std::collections::BTreeSet;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use bookclerk_fingerprint::window::{self, Window};
use bookclerk_library::{FoundBook, LibraryStore, WorkScope};
use bookclerk_plugin_abi::library::{
    check_book_lookup, check_book_matches, check_book_page, check_book_search, check_download_ask,
    check_download_page, check_download_query, check_fingerprint_bytes, check_fingerprint_page,
    check_fingerprint_query, check_fingerprint_read, check_holding_page, check_holding_query,
    check_listing_page, check_listing_query, check_match_query, check_name_page, check_name_query,
    check_shelf_patron, check_shelf_query, check_store_book_page, check_store_search, CheckedPage,
    LibraryArea, DOWNLOAD_WRITE_SCOPE, HOLDING_IDENTITY_SCOPE,
};
use bookclerk_plugin_abi::{
    BookLookup, BookMatches, BookPage, BookSearch, Discover, DownloadAsk, DownloadAskOutcome,
    DownloadAsked, DownloadPage, DownloadQuery, FingerprintBytes, FingerprintPage,
    FingerprintQuery, FingerprintRead, HoldingPage, HoldingQuery, Library, LibraryBook,
    ListingPage, ListingQuery, MatchQuery, NamePage, NameQuery, PluginError, ShelfList, ShelfQuery,
    StoreBookPage, StoreSearch, DISCOVER_CALLS_PER_MINUTE, LIBRARY_CALLS_PER_MINUTE,
    MAX_FINGERPRINT_READ_BYTES,
};
use bookclerk_plugin_catalog::PluginKey;

use crate::call_window::{CallWindow, MeteredBinding};

/// Plugin ABI result (the wire error the guest receives).
type Result<T> = std::result::Result<T, PluginError>;

/// A download a plugin asks for, once the library found the book.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginDownload {
    /// Canonical key of the plugin that asks.
    pub plugin_key: String,
    /// The book, and the edition when the plugin named one.
    pub book: FoundBook,
    /// The patron it asks for, who may see the book. Whether they may ask
    /// for books is still to be checked.
    pub patron: Option<i64>,
}

/// What the running host does for the `LIBRARY` and `DISCOVER` bindings.
///
/// Scopes, budgets and parameters are checked before a call arrives here.
#[async_trait]
pub trait LibraryServices: Send + Sync {
    /// A public, token-free page for a held work the patron may see.
    /// Hosts that cannot verify a public web app return no link.
    async fn public_book_url(&self, _work_id: &str) -> Option<String> {
        None
    }

    /// Finds books of the library by words, best first.
    ///
    /// # Arguments
    ///
    /// * `library` - The library the plugin runs for.
    /// * `query` - The words.
    /// * `scope` - What the answer may show; `None` for everything.
    /// * `page` - The checked cursor and limit.
    ///
    /// # Errors
    ///
    /// `invalid_params` for words that do not parse, `invalid_cursor` for a
    /// cursor of other words, `unavailable` while the index is not built.
    async fn find_books(
        &self,
        library: &LibraryStore,
        query: &str,
        scope: Option<WorkScope>,
        page: CheckedPage<'_>,
    ) -> Result<BookPage>;

    /// Queues a download of a book an account of the library holds.
    ///
    /// # Errors
    ///
    /// `forbidden` when the patron may not ask for books or no account can
    /// download it, `unavailable` when it cannot be queued now.
    async fn request_download(
        &self,
        library: &LibraryStore,
        ask: PluginDownload,
    ) -> Result<DownloadAskOutcome>;

    /// Searches the stores.
    ///
    /// # Arguments
    ///
    /// As [`Self::find_books`].
    ///
    /// # Errors
    ///
    /// `unavailable` when the stores do not answer in time.
    async fn search_stores(
        &self,
        library: &LibraryStore,
        query: &str,
        scope: Option<WorkScope>,
        page: CheckedPage<'_>,
    ) -> Result<StoreBookPage>;

    /// The shelves recommended to a patron.
    ///
    /// # Arguments
    ///
    /// * `library` - The library the plugin runs for.
    /// * `patron` - Whose; an active patron.
    /// * `scope` - What they may see.
    ///
    /// # Errors
    ///
    /// `unavailable` when the library cannot be read.
    async fn shelves(
        &self,
        library: &LibraryStore,
        patron: i64,
        scope: Option<WorkScope>,
    ) -> Result<ShelfList>;

    /// The books on one of them, best first.
    ///
    /// # Arguments
    ///
    /// As [`Self::shelves`], with the shelf's id and the checked page.
    ///
    /// # Errors
    ///
    /// `not_found` for a shelf the patron does not have, `invalid_cursor`
    /// for a cursor this did not answer.
    async fn shelf(
        &self,
        library: &LibraryStore,
        patron: i64,
        scope: Option<WorkScope>,
        shelf_id: &str,
        page: CheckedPage<'_>,
    ) -> Result<StoreBookPage>;

    /// How well books go with a patron's taste, whether the library has them
    /// for them and, when asked, where they can buy or hear them.
    ///
    /// # Arguments
    ///
    /// As [`Self::shelves`], with the checked books.
    ///
    /// # Returns
    ///
    /// One match for each book, in order.
    ///
    /// # Errors
    ///
    /// `unavailable` when the library cannot be read.
    async fn matches(
        &self,
        library: &LibraryStore,
        patron: i64,
        scope: Option<WorkScope>,
        query: &MatchQuery,
    ) -> Result<BookMatches>;
}

/// The running host's services; `None` in a process that runs none, such as
/// the command line.
static SERVICES: RwLock<Option<Arc<dyn LibraryServices>>> = RwLock::new(None);

/// Installs what the running host does for the `LIBRARY` and `DISCOVER`
/// bindings. Until then the calls that need it answer `unavailable`.
///
/// # Arguments
///
/// * `services` - The host's services. They replace the ones before.
pub fn set_library_services(services: Arc<dyn LibraryServices>) {
    match SERVICES.write() {
        Ok(mut slot) => *slot = Some(services),
        Err(poisoned) => *poisoned.into_inner() = Some(services),
    }
}

/// The services set by [`set_library_services`].
fn installed_services() -> Option<Arc<dyn LibraryServices>> {
    match SERVICES.read() {
        Ok(slot) => slot.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    }
}

/// The published package a stored plugin key names; `None` for a plugin from
/// a folder or a private registry.
fn public_package(plugin_key: &str) -> Option<String> {
    PluginKey::parse(plugin_key).ok()?.public_package()
}

/// What one session's `LIBRARY` and `DISCOVER` bindings work with.
#[derive(Clone)]
pub(crate) struct HostLibrary {
    /// The library asked.
    store: LibraryStore,
    /// Canonical plugin key: whose product ids a book's name means, and who
    /// a download is recorded for.
    plugin_key: Arc<str>,
    /// The approved consent scopes, by name.
    scopes: Arc<BTreeSet<String>>,
    /// Reads the running host's services, which may be installed after the
    /// session opened.
    services: fn() -> Option<Arc<dyn LibraryServices>>,
    /// Budget of `LIBRARY` calls, shared by every open of the session (and by
    /// every session of the plugin, see [`Self::sharing_calls`]).
    library_calls: CallWindow,
    /// Budget of `DISCOVER` calls, shared by every open of the session (and by
    /// every session of the plugin, see [`Self::sharing_calls`]).
    discover_calls: CallWindow,
}

impl HostLibrary {
    /// Builds the hook for a session.
    ///
    /// # Arguments
    ///
    /// * `store` - The library.
    /// * `plugin_key` - Canonical plugin key.
    /// * `scopes` - The approved consent scopes, by name.
    pub(crate) fn new(store: LibraryStore, plugin_key: &str, scopes: &[String]) -> Self {
        let per_minute = |calls: u32| usize::try_from(calls).unwrap_or(usize::MAX);
        Self {
            store,
            plugin_key: plugin_key.into(),
            scopes: Arc::new(scopes.iter().cloned().collect()),
            services: installed_services,
            library_calls: CallWindow::new(per_minute(LIBRARY_CALLS_PER_MINUTE)),
            discover_calls: CallWindow::new(per_minute(DISCOVER_CALLS_PER_MINUTE)),
        }
    }

    /// Counts the calls with every other session of the plugin on this
    /// computer, so opening more sessions asks no more.
    pub(crate) fn sharing_calls(mut self) -> Self {
        let per_minute = |calls: u32| usize::try_from(calls).unwrap_or(usize::MAX);
        let key = &self.plugin_key;
        self.library_calls = CallWindow::of_plugin(
            key,
            MeteredBinding::Library,
            per_minute(LIBRARY_CALLS_PER_MINUTE),
        );
        self.discover_calls = CallWindow::of_plugin(
            key,
            MeteredBinding::Discover,
            per_minute(DISCOVER_CALLS_PER_MINUTE),
        );
        self
    }

    /// Whether a scope of one of `areas` is approved.
    fn any_of(&self, areas: &[LibraryArea]) -> bool {
        areas
            .iter()
            .any(|area| self.scopes.contains(&area.read_scope()))
    }

    /// The `LIBRARY` binding, when any of its scopes is approved.
    pub(crate) fn library(&self) -> Option<Arc<dyn Library>> {
        (self.any_of(&LibraryArea::LIBRARY) || self.scopes.contains(DOWNLOAD_WRITE_SCOPE))
            .then(|| Arc::new(self.clone()) as Arc<dyn Library>)
    }

    /// The `DISCOVER` binding, when any of its scopes is approved.
    pub(crate) fn discover(&self) -> Option<Arc<dyn Discover>> {
        self.any_of(&LibraryArea::DISCOVER)
            .then(|| Arc::new(self.clone()) as Arc<dyn Discover>)
    }

    /// Requires an approved scope.
    ///
    /// # Errors
    ///
    /// `forbidden`, naming the scope.
    fn require(&self, scope: &str) -> Result<()> {
        if self.scopes.contains(scope) {
            Ok(())
        } else {
            Err(PluginError::forbidden(format!(
                "an Administrator has not approved `{scope}` for this plugin"
            )))
        }
    }

    /// Counts one `LIBRARY` call and requires its scope.
    ///
    /// # Errors
    ///
    /// `rate_limited` when the minute is spent, or `forbidden`.
    fn admit_library(&self, scope: &str) -> Result<()> {
        if !self.library_calls.admit() {
            return Err(PluginError::rate_limited(
                format!("at most {LIBRARY_CALLS_PER_MINUTE} env.LIBRARY calls a minute"),
                None,
            ));
        }
        self.require(scope)
    }

    /// Counts one `DISCOVER` call and requires its scope.
    ///
    /// # Errors
    ///
    /// `rate_limited` when the minute is spent, or `forbidden`.
    fn admit_discover(&self, area: LibraryArea) -> Result<()> {
        if !self.discover_calls.admit() {
            return Err(PluginError::rate_limited(
                format!("at most {DISCOVER_CALLS_PER_MINUTE} env.DISCOVER calls a minute"),
                None,
            ));
        }
        self.require(&area.read_scope())
    }

    /// A page of store books as this plugin may see it. A work id says that
    /// the library knows the book, which is for `library.books:read` to
    /// show; without that scope the books carry none.
    fn without_unapproved_work_ids(&self, mut page: StoreBookPage) -> StoreBookPage {
        if !self.scopes.contains(&LibraryArea::Books.read_scope()) {
            for book in &mut page.books {
                book.work_id = None;
            }
        }
        page
    }

    /// The running host's services.
    ///
    /// # Errors
    ///
    /// `unavailable` in a process that runs none.
    fn running(&self) -> Result<Arc<dyn LibraryServices>> {
        (self.services)().ok_or_else(|| {
            PluginError::unavailable("only a running library answers this; try again later")
        })
    }
}

#[async_trait(?Send)]
impl Library for HostLibrary {
    async fn search(&self, params: BookSearch) -> Result<BookPage> {
        self.admit_library(&LibraryArea::Books.read_scope())?;
        let checked = check_book_search(&params)?;
        let scope = self.store.plugin_view(checked.for_patron).await?;
        let page = match checked.query {
            Some(query) => {
                self.running()?
                    .find_books(&self.store, query, scope, checked.page)
                    .await?
            }
            None => self.store.plugin_books(checked.page, scope).await?,
        };
        check_book_page(&page, checked.page.limit)?;
        Ok(page)
    }

    async fn get(&self, params: BookLookup) -> Result<LibraryBook> {
        self.admit_library(&LibraryArea::Books.read_scope())?;
        let (name, patron) = check_book_lookup(&params)?;
        let scope = self.store.plugin_view(patron).await?;
        let mut book = self
            .store
            .plugin_book_detail(name, &self.plugin_key, scope.as_ref())
            .await?;
        if patron.is_some() && book.held {
            if let Some(host) = (self.services)() {
                book.library_url = host.public_book_url(&book.work_id).await;
            }
        }
        Ok(book)
    }

    async fn names(&self, params: NameQuery) -> Result<NamePage> {
        self.admit_library(&LibraryArea::Books.read_scope())?;
        let (patron, page) = check_name_query(&params)?;
        let scope = self.store.plugin_view(patron).await?;
        let names = self
            .store
            .plugin_names(params.kind, page, scope.as_ref())
            .await?;
        check_name_page(&names, page.limit)?;
        Ok(names)
    }

    async fn downloads(&self, params: DownloadQuery) -> Result<DownloadPage> {
        self.admit_library(&LibraryArea::Downloads.read_scope())?;
        let (work_id, page) = check_download_query(&params)?;
        let downloads = self
            .store
            .plugin_downloads(params.state, work_id, page)
            .await?;
        check_download_page(&downloads, params.state, page.limit)?;
        Ok(downloads)
    }

    async fn request_download(&self, params: DownloadAsk) -> Result<DownloadAsked> {
        self.admit_library(DOWNLOAD_WRITE_SCOPE)?;
        let (name, patron) = check_download_ask(&params)?;
        let scope = self.store.plugin_view(patron).await?;
        let book = self
            .store
            .plugin_book(name, &self.plugin_key, scope.as_ref())
            .await?;
        let ask = PluginDownload {
            plugin_key: self.plugin_key.to_string(),
            book,
            patron,
        };
        let outcome = self.running()?.request_download(&self.store, ask).await?;
        Ok(DownloadAsked { outcome })
    }

    async fn holdings(&self, params: HoldingQuery) -> Result<HoldingPage> {
        self.admit_library(&LibraryArea::Holdings.read_scope())?;
        let checked = check_holding_query(&params)?;
        if checked.patron.is_some() {
            self.require(HOLDING_IDENTITY_SCOPE)?;
        }
        let identity = self.scopes.contains(HOLDING_IDENTITY_SCOPE);
        let page = self.store.plugin_holdings(&checked, identity).await?;
        check_holding_page(&page, checked.page.limit, identity)?;
        Ok(page)
    }

    async fn fingerprints(&self, params: FingerprintQuery) -> Result<FingerprintPage> {
        self.admit_library(&LibraryArea::Fingerprints.read_scope())?;
        let page = check_fingerprint_query(&params)?;
        let answer = self.store.plugin_fingerprints(page).await?;
        check_fingerprint_page(&answer, page.limit)?;
        Ok(answer)
    }

    async fn fingerprint(&self, params: FingerprintRead) -> Result<FingerprintBytes> {
        self.admit_library(&LibraryArea::Fingerprints.read_scope())?;
        check_fingerprint_read(&params)?;
        let gone = || PluginError::not_found("the library stores no such fingerprint");
        let window = Window::new(params.offset, MAX_FINGERPRINT_READ_BYTES);
        let (first, count) = window.segments();
        let print = self
            .store
            .fingerprint_segments(&params.digest, first, count)
            .await
            .map_err(|err| {
                tracing::warn!(error = %err, "a stored fingerprint could not be read");
                PluginError::unavailable("the library cannot be read now")
            })?
            .filter(|print| print.algorithm == bookclerk_fingerprint::ALGORITHM)
            .ok_or_else(gone)?;
        let size = window::size(print.hashes).ok_or_else(gone)?;
        let bytes = window.cut(print.hashes, &print.segments).map_err(|err| {
            tracing::warn!(error = %err, "a stored fingerprint does not decode");
            PluginError::internal("the stored fingerprint is damaged")
        })?;
        let answer = FingerprintBytes { bytes, size };
        check_fingerprint_bytes(&answer, params.offset)?;
        Ok(answer)
    }

    async fn listings(&self, params: ListingQuery) -> Result<ListingPage> {
        self.admit_library(&LibraryArea::Listings.read_scope())?;
        let page = check_listing_query(&params)?;
        let answer = self.store.plugin_listings(page, public_package).await?;
        check_listing_page(&answer, page.limit)?;
        Ok(answer)
    }
}

#[async_trait(?Send)]
impl Discover for HostLibrary {
    async fn search(&self, params: StoreSearch) -> Result<StoreBookPage> {
        self.admit_discover(LibraryArea::Search)?;
        let checked = check_store_search(&params)?;
        let scope = self.store.plugin_view(checked.for_patron).await?;
        let page = self
            .running()?
            .search_stores(&self.store, checked.query, scope, checked.page)
            .await?;
        check_store_book_page(&page, checked.page.limit)?;
        Ok(self.without_unapproved_work_ids(page))
    }

    async fn shelves(&self, patron_id: String) -> Result<ShelfList> {
        self.admit_discover(LibraryArea::Shelves)?;
        let patron = check_shelf_patron(&patron_id)?;
        let scope = self.store.plugin_view(Some(patron)).await?;
        self.running()?.shelves(&self.store, patron, scope).await
    }

    async fn shelf(&self, params: ShelfQuery) -> Result<StoreBookPage> {
        self.admit_discover(LibraryArea::Shelves)?;
        let checked = check_shelf_query(&params)?;
        let scope = self.store.plugin_view(Some(checked.patron)).await?;
        let page = self
            .running()?
            .shelf(
                &self.store,
                checked.patron,
                scope,
                checked.shelf_id,
                checked.page,
            )
            .await?;
        check_store_book_page(&page, checked.page.limit)?;
        Ok(self.without_unapproved_work_ids(page))
    }

    async fn matches(&self, mut params: MatchQuery) -> Result<BookMatches> {
        self.admit_discover(LibraryArea::Matches)?;
        let patron = check_match_query(&params)?;
        let approved = self.scopes.contains(&LibraryArea::Books.read_scope());
        if !approved {
            params.radar_limit = None;
        }
        let scope = self.store.plugin_view(Some(patron)).await?;
        let mut answer = self
            .running()?
            .matches(&self.store, patron, scope, &params)
            .await?;
        if !approved {
            for book in &mut answer.books {
                book.library_url = None;
                book.discover_url = None;
                book.radar.clear();
            }
        }
        check_book_matches(&answer, &params)?;
        Ok(answer)
    }
}

#[cfg(test)]
#[allow(clippy::expect_used, clippy::unwrap_used)]
#[path = "library_binding_tests.rs"]
mod tests;
