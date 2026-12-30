//! Cap'n Proto glue for the `Library` and `Discover` bindings the host
//! serves and a guest calls.
//!
//! Both sides apply the checks in [`crate::library`] before anything crosses
//! the wire. Consent is not checked here: the host's own implementation
//! knows which scopes were approved.

use std::rc::Rc;
use std::sync::Arc;

use super::from_capnp;
use crate::generated::{
    read_book_lookup, read_book_page_reply, read_book_search, read_download_ask,
    read_download_ask_reply, read_download_page_reply, read_download_query,
    read_fingerprint_bytes_reply, read_fingerprint_page_reply, read_fingerprint_query,
    read_fingerprint_read, read_holding_page_reply, read_holding_query, read_library_book_reply,
    read_listing_page_reply, read_listing_query, read_name_page_reply, read_name_query,
    read_shelf_list_reply, read_shelf_query, read_store_book_page_reply, read_store_search,
    read_vector_page_reply, read_vector_query, write_book_lookup, write_book_page_reply,
    write_book_search, write_download_ask, write_download_ask_reply, write_download_page_reply,
    write_download_query, write_fingerprint_bytes_reply, write_fingerprint_page_reply,
    write_fingerprint_query, write_fingerprint_read, write_holding_page_reply, write_holding_query,
    write_library_book_reply, write_listing_page_reply, write_listing_query, write_name_page_reply,
    write_name_query, write_shelf_list_reply, write_shelf_query, write_store_book_page_reply,
    write_store_search, write_vector_page_reply, write_vector_query, BookLookup, BookPage,
    BookSearch, DownloadAsk, DownloadAsked, DownloadPage, DownloadQuery, FingerprintBytes,
    FingerprintPage, FingerprintQuery, FingerprintRead, HoldingPage, HoldingQuery, LibraryBook,
    ListingPage, ListingQuery, NamePage, NameQuery, ShelfList, ShelfQuery, StoreBookPage,
    StoreSearch, VectorPage, VectorQuery,
};
use crate::library::{
    check_book_lookup, check_book_page, check_book_search, check_download_ask, check_download_page,
    check_download_query, check_fingerprint_bytes, check_fingerprint_page, check_fingerprint_query,
    check_fingerprint_read, check_holding_page, check_holding_query, check_listing_page,
    check_listing_query, check_name_page, check_name_query, check_shelf_patron, check_shelf_query,
    check_store_book_page, check_store_search, check_vector_page, check_vector_query,
};
use crate::plugin_capnp::{discover as discover_capnp, library as library_capnp};
use crate::{Discover, Library, Result};

/// Host-side server for the [`Library`] binding handed to a guest on
/// `Bindings.library`.
pub(super) struct LibraryServer {
    /// Host implementation, which checks consent.
    pub(super) inner: Arc<dyn Library>,
}

/// Runs one served call: reads `$value` from the request, answers its
/// `$check` failure, or else what `$answer` evaluates to. `$answer` sees the
/// value and what the check made of it.
macro_rules! serve {
    ($params:ident, $results:ident, $read:ident, $write:ident, $check:ident,
     |$value:ident, $checked:pat_param| $answer:expr) => {{
        let $value = $read($params.get()?.get_params()?)?;
        let outcome = match $check(&$value) {
            Ok($checked) => $answer,
            Err(err) => Err(err),
        };
        $write($results.get().init_result(), &outcome)
    }};
}

impl library_capnp::Server for LibraryServer {
    async fn search(
        self: Rc<Self>,
        params: library_capnp::SearchParams,
        mut results: library_capnp::SearchResults,
    ) -> capnp::Result<()> {
        serve!(
            params,
            results,
            read_book_search,
            write_book_page_reply,
            check_book_search,
            |ask, checked| self.inner.search(ask.clone()).await.and_then(|page| {
                check_book_page(&page, checked.page.limit)?;
                Ok(page)
            })
        )
    }

    async fn get(
        self: Rc<Self>,
        params: library_capnp::GetParams,
        mut results: library_capnp::GetResults,
    ) -> capnp::Result<()> {
        serve!(
            params,
            results,
            read_book_lookup,
            write_library_book_reply,
            check_book_lookup,
            |ask, _| self.inner.get(ask.clone()).await
        )
    }

    async fn names(
        self: Rc<Self>,
        params: library_capnp::NamesParams,
        mut results: library_capnp::NamesResults,
    ) -> capnp::Result<()> {
        serve!(
            params,
            results,
            read_name_query,
            write_name_page_reply,
            check_name_query,
            |ask, (_, asked)| self.inner.names(ask.clone()).await.and_then(|page| {
                check_name_page(&page, asked.limit)?;
                Ok(page)
            })
        )
    }

    async fn downloads(
        self: Rc<Self>,
        params: library_capnp::DownloadsParams,
        mut results: library_capnp::DownloadsResults,
    ) -> capnp::Result<()> {
        serve!(
            params,
            results,
            read_download_query,
            write_download_page_reply,
            check_download_query,
            |ask, (_, asked)| self.inner.downloads(ask.clone()).await.and_then(|page| {
                check_download_page(&page, ask.state, asked.limit)?;
                Ok(page)
            })
        )
    }

    async fn request_download(
        self: Rc<Self>,
        params: library_capnp::RequestDownloadParams,
        mut results: library_capnp::RequestDownloadResults,
    ) -> capnp::Result<()> {
        serve!(
            params,
            results,
            read_download_ask,
            write_download_ask_reply,
            check_download_ask,
            |ask, _| self.inner.request_download(ask.clone()).await
        )
    }

    async fn holdings(
        self: Rc<Self>,
        params: library_capnp::HoldingsParams,
        mut results: library_capnp::HoldingsResults,
    ) -> capnp::Result<()> {
        serve!(
            params,
            results,
            read_holding_query,
            write_holding_page_reply,
            check_holding_query,
            |ask, checked| self.inner.holdings(ask.clone()).await.and_then(|page| {
                check_holding_page(&page, checked.page.limit, true)?;
                Ok(page)
            })
        )
    }

    async fn fingerprints(
        self: Rc<Self>,
        params: library_capnp::FingerprintsParams,
        mut results: library_capnp::FingerprintsResults,
    ) -> capnp::Result<()> {
        serve!(
            params,
            results,
            read_fingerprint_query,
            write_fingerprint_page_reply,
            check_fingerprint_query,
            |ask, checked| self.inner.fingerprints(ask.clone()).await.and_then(|page| {
                check_fingerprint_page(&page, checked.limit)?;
                Ok(page)
            })
        )
    }

    async fn fingerprint(
        self: Rc<Self>,
        params: library_capnp::FingerprintParams,
        mut results: library_capnp::FingerprintResults,
    ) -> capnp::Result<()> {
        serve!(
            params,
            results,
            read_fingerprint_read,
            write_fingerprint_bytes_reply,
            check_fingerprint_read,
            |ask, ()| self
                .inner
                .fingerprint(ask.clone())
                .await
                .and_then(|answer| {
                    check_fingerprint_bytes(&answer, ask.offset)?;
                    Ok(answer)
                })
        )
    }

    async fn listings(
        self: Rc<Self>,
        params: library_capnp::ListingsParams,
        mut results: library_capnp::ListingsResults,
    ) -> capnp::Result<()> {
        serve!(
            params,
            results,
            read_listing_query,
            write_listing_page_reply,
            check_listing_query,
            |ask, checked| self.inner.listings(ask.clone()).await.and_then(|page| {
                check_listing_page(&page, checked.limit)?;
                Ok(page)
            })
        )
    }

    async fn vectors(
        self: Rc<Self>,
        params: library_capnp::VectorsParams,
        mut results: library_capnp::VectorsResults,
    ) -> capnp::Result<()> {
        serve!(
            params,
            results,
            read_vector_query,
            write_vector_page_reply,
            check_vector_query,
            |ask, checked| self.inner.vectors(ask.clone()).await.and_then(|page| {
                check_vector_page(&page, checked.limit)?;
                Ok(page)
            })
        )
    }
}

/// Runs one client call: checks `$params`, sends them as the request's
/// `params`, and reads the reply union.
macro_rules! call {
    ($client:expr, $request:ident, $params:ident, $check:ident, $write:ident, $read:ident) => {{
        $check(&$params)?;
        let mut req = $client.$request();
        $write(req.get().init_params(), &$params).map_err(from_capnp)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        $read(reply_result!(reply)).map_err(from_capnp)?
    }};
}

/// Guest-side client for the host [`Library`] binding.
#[derive(Clone)]
pub struct LibraryClient {
    /// The host's `Library` capability.
    client: library_capnp::Client,
}

impl LibraryClient {
    /// Wraps a `Library` capability client.
    #[must_use]
    pub fn new(client: library_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl Library for LibraryClient {
    async fn search(&self, params: BookSearch) -> Result<BookPage> {
        call!(
            self.client,
            search_request,
            params,
            check_book_search,
            write_book_search,
            read_book_page_reply
        )
    }

    async fn get(&self, params: BookLookup) -> Result<LibraryBook> {
        call!(
            self.client,
            get_request,
            params,
            check_book_lookup,
            write_book_lookup,
            read_library_book_reply
        )
    }

    async fn names(&self, params: NameQuery) -> Result<NamePage> {
        call!(
            self.client,
            names_request,
            params,
            check_name_query,
            write_name_query,
            read_name_page_reply
        )
    }

    async fn downloads(&self, params: DownloadQuery) -> Result<DownloadPage> {
        call!(
            self.client,
            downloads_request,
            params,
            check_download_query,
            write_download_query,
            read_download_page_reply
        )
    }

    async fn request_download(&self, params: DownloadAsk) -> Result<DownloadAsked> {
        call!(
            self.client,
            request_download_request,
            params,
            check_download_ask,
            write_download_ask,
            read_download_ask_reply
        )
    }

    async fn holdings(&self, params: HoldingQuery) -> Result<HoldingPage> {
        call!(
            self.client,
            holdings_request,
            params,
            check_holding_query,
            write_holding_query,
            read_holding_page_reply
        )
    }

    async fn fingerprints(&self, params: FingerprintQuery) -> Result<FingerprintPage> {
        call!(
            self.client,
            fingerprints_request,
            params,
            check_fingerprint_query,
            write_fingerprint_query,
            read_fingerprint_page_reply
        )
    }

    async fn fingerprint(&self, params: FingerprintRead) -> Result<FingerprintBytes> {
        call!(
            self.client,
            fingerprint_request,
            params,
            check_fingerprint_read,
            write_fingerprint_read,
            read_fingerprint_bytes_reply
        )
    }

    async fn listings(&self, params: ListingQuery) -> Result<ListingPage> {
        call!(
            self.client,
            listings_request,
            params,
            check_listing_query,
            write_listing_query,
            read_listing_page_reply
        )
    }

    async fn vectors(&self, params: VectorQuery) -> Result<VectorPage> {
        call!(
            self.client,
            vectors_request,
            params,
            check_vector_query,
            write_vector_query,
            read_vector_page_reply
        )
    }
}

/// Host-side server for the [`Discover`] binding handed to a guest on
/// `Bindings.discover`.
pub(super) struct DiscoverServer {
    /// Host implementation, which checks consent.
    pub(super) inner: Arc<dyn Discover>,
}

impl discover_capnp::Server for DiscoverServer {
    async fn search(
        self: Rc<Self>,
        params: discover_capnp::SearchParams,
        mut results: discover_capnp::SearchResults,
    ) -> capnp::Result<()> {
        serve!(
            params,
            results,
            read_store_search,
            write_store_book_page_reply,
            check_store_search,
            |ask, checked| self.inner.search(ask.clone()).await.and_then(|page| {
                check_store_book_page(&page, checked.page.limit)?;
                Ok(page)
            })
        )
    }

    async fn shelves(
        self: Rc<Self>,
        params: discover_capnp::ShelvesParams,
        mut results: discover_capnp::ShelvesResults,
    ) -> capnp::Result<()> {
        let patron_id = super::text_of(params.get()?.get_patron_id()?);
        let outcome = match check_shelf_patron(&patron_id) {
            Ok(_) => self.inner.shelves(patron_id).await,
            Err(err) => Err(err),
        };
        write_shelf_list_reply(results.get().init_result(), &outcome)
    }

    async fn shelf(
        self: Rc<Self>,
        params: discover_capnp::ShelfParams,
        mut results: discover_capnp::ShelfResults,
    ) -> capnp::Result<()> {
        serve!(
            params,
            results,
            read_shelf_query,
            write_store_book_page_reply,
            check_shelf_query,
            |ask, checked| self.inner.shelf(ask.clone()).await.and_then(|page| {
                check_store_book_page(&page, checked.page.limit)?;
                Ok(page)
            })
        )
    }
}

/// Guest-side client for the host [`Discover`] binding.
#[derive(Clone)]
pub struct DiscoverClient {
    /// The host's `Discover` capability.
    client: discover_capnp::Client,
}

impl DiscoverClient {
    /// Wraps a `Discover` capability client.
    #[must_use]
    pub fn new(client: discover_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl Discover for DiscoverClient {
    async fn search(&self, params: StoreSearch) -> Result<StoreBookPage> {
        call!(
            self.client,
            search_request,
            params,
            check_store_search,
            write_store_search,
            read_store_book_page_reply
        )
    }

    async fn shelves(&self, patron_id: String) -> Result<ShelfList> {
        check_shelf_patron(&patron_id)?;
        let mut req = self.client.shelves_request();
        req.get().set_patron_id(&patron_id);
        let reply = req.send().promise.await.map_err(from_capnp)?;
        read_shelf_list_reply(reply_result!(reply)).map_err(from_capnp)?
    }

    async fn shelf(&self, params: ShelfQuery) -> Result<StoreBookPage> {
        call!(
            self.client,
            shelf_request,
            params,
            check_shelf_query,
            write_shelf_query,
            read_store_book_page_reply
        )
    }
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc, clippy::missing_errors_doc)]
#[path = "rpc_library_tests.rs"]
mod tests;
