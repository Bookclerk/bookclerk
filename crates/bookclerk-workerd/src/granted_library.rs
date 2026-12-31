//! `POST /library/<op>` and `POST /discover/<op>` on the granted reverse
//! channel: a workerd isolate's `env.LIBRARY` and `env.DISCOVER` calls,
//! parsed and answered over plain byte slices.
//!
//! The same grant token reaches these and the `/activity/<op>` and
//! `/patrons/<op>` calls of [`crate::granted_activity`]; [`BindingCall`] is
//! any of the four. Every request is checked with the same
//! `bookclerk_plugin_abi::library` rules the host applies again when it
//! serves `Library` and `Discover`. Whether the operator approved a call's
//! scope is the host's check. Keeping parsing sans-IO lets the
//! `library_route` fuzz target drive the code the bridge runs.

use std::rc::Rc;

use bookclerk_plugin_abi::library::{
    check_book_lookup, check_book_search, check_download_ask, check_download_query,
    check_fingerprint_query, check_fingerprint_read, check_holding_query, check_listing_query,
    check_match_query, check_name_query, check_shelf_patron, check_shelf_query, check_store_search,
};
use bookclerk_plugin_abi::{
    BookLookup, BookMatches, BookPage, BookSearch, Discover, DownloadAsk, DownloadAsked,
    DownloadPage, DownloadQuery, FingerprintBytes, FingerprintPage, FingerprintQuery,
    FingerprintRead, HoldingPage, HoldingQuery, Library, LibraryBook, ListingPage, ListingQuery,
    MatchQuery, NamePage, NameQuery, PluginError, ShelfList, ShelfQuery, StoreBookPage,
    StoreSearch,
};
use serde::{Deserialize, Serialize};

use crate::granted_activity::{
    activity_reply_json, decode, parse_activity_call, run_activity_call, ActivityCall,
    ActivityGrant, ACTIVITY_ROUTE_PATHS,
};

/// Paths the route serves.
pub const LIBRARY_ROUTE_PATHS: [&str; 13] = [
    "/library/search",
    "/library/get",
    "/library/names",
    "/library/downloads",
    "/library/request",
    "/library/holdings",
    "/discover/search",
    "/discover/shelves",
    "/discover/shelf",
    "/library/fingerprints",
    "/library/fingerprint",
    "/library/listings",
    "/discover/matches",
];

/// The host stubs behind `env.LIBRARY` and `env.DISCOVER`; the one the
/// operator approved nothing for is absent.
#[derive(Clone, Default)]
pub struct LibraryGrant {
    /// Host side of `env.LIBRARY`.
    pub library: Option<Rc<dyn Library>>,
    /// Host side of `env.DISCOVER`.
    pub discover: Option<Rc<dyn Discover>>,
}

/// The host stubs one `[bindings]` grant token reaches.
#[derive(Clone, Default)]
pub struct BindingGrant {
    /// `env.ACTIVITY` and `env.PATRONS`.
    pub activity: ActivityGrant,
    /// `env.LIBRARY` and `env.DISCOVER`.
    pub library: LibraryGrant,
}

impl BindingGrant {
    /// Whether it reaches nothing, so no token is worth minting.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.activity.activity.is_none()
            && self.activity.patrons.is_none()
            && self.library.library.is_none()
            && self.library.discover.is_none()
    }
}

/// `POST /discover/shelves` body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoutePatron {
    /// The patron whose shelves are asked for.
    pub patron_id: String,
}

/// One checked `env.LIBRARY` or `env.DISCOVER` call, ready for the host.
#[derive(Debug, Clone, PartialEq)]
pub enum LibraryCall {
    /// `Library.search`.
    Search(BookSearch),
    /// `Library.get`.
    Get(BookLookup),
    /// `Library.names`.
    Names(NameQuery),
    /// `Library.downloads`.
    Downloads(DownloadQuery),
    /// `Library.requestDownload`.
    Request(DownloadAsk),
    /// `Library.holdings`.
    Holdings(HoldingQuery),
    /// `Discover.search`.
    Stores(StoreSearch),
    /// `Discover.shelves`.
    Shelves(String),
    /// `Discover.shelf`.
    Shelf(ShelfQuery),
    /// `Discover.matches`.
    Matches(MatchQuery),
    /// `Library.fingerprints`.
    Fingerprints(FingerprintQuery),
    /// `Library.fingerprint`.
    Fingerprint(FingerprintRead),
    /// `Library.listings`.
    Listings(ListingQuery),
}

/// What the host answered one [`LibraryCall`] with.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum LibraryReply {
    /// A page of the library's books.
    Books(BookPage),
    /// One book in full.
    Book(Box<LibraryBook>),
    /// A page of series, people or genres.
    Names(NamePage),
    /// A page of downloads.
    Downloads(DownloadPage),
    /// What asking for a download came to.
    Asked(DownloadAsked),
    /// A page of holdings.
    Holdings(HoldingPage),
    /// A page of books in the stores.
    StoreBooks(StoreBookPage),
    /// A patron's shelves.
    Shelves(ShelfList),
    /// How books go with a patron's taste.
    Matches(BookMatches),
    /// A page of fingerprinted copies.
    Fingerprints(FingerprintPage),
    /// Part of a fingerprint; its bytes are base64.
    Fingerprint(FingerprintBytes),
    /// A page of store listings.
    Listings(ListingPage),
}

/// One checked call to any of the `[bindings]` bindings.
#[derive(Debug, Clone, PartialEq)]
pub enum BindingCall {
    /// `env.ACTIVITY` or `env.PATRONS`.
    Activity(ActivityCall),
    /// `env.LIBRARY` or `env.DISCOVER`.
    Library(LibraryCall),
}

/// Parses and checks one call.
///
/// # Arguments
///
/// * `path` - Request path, one of [`LIBRARY_ROUTE_PATHS`].
/// * `body` - Request body bytes, already bounded by
///   [`crate::granted_activity::MAX_ACTIVITY_ROUTE_BODY_BYTES`].
///
/// # Returns
///
/// The call, with every field within the ABI limits.
///
/// # Errors
///
/// Returns `not_found` for a path the route does not serve, and
/// `invalid_params` or `invalid_cursor` for malformed JSON or a field the
/// ABI refuses.
pub fn parse_library_call(path: &str, body: &[u8]) -> Result<LibraryCall, PluginError> {
    Ok(match path {
        "/library/search" => {
            let params: BookSearch = decode(path, body)?;
            check_book_search(&params)?;
            LibraryCall::Search(params)
        }
        "/library/get" => {
            let params: BookLookup = decode(path, body)?;
            check_book_lookup(&params)?;
            LibraryCall::Get(params)
        }
        "/library/names" => {
            let params: NameQuery = decode(path, body)?;
            check_name_query(&params)?;
            LibraryCall::Names(params)
        }
        "/library/downloads" => {
            let params: DownloadQuery = decode(path, body)?;
            check_download_query(&params)?;
            LibraryCall::Downloads(params)
        }
        "/library/request" => {
            let params: DownloadAsk = decode(path, body)?;
            check_download_ask(&params)?;
            LibraryCall::Request(params)
        }
        "/library/holdings" => {
            let params: HoldingQuery = decode(path, body)?;
            check_holding_query(&params)?;
            LibraryCall::Holdings(params)
        }
        "/discover/search" => {
            let params: StoreSearch = decode(path, body)?;
            check_store_search(&params)?;
            LibraryCall::Stores(params)
        }
        "/discover/shelves" => {
            let route: RoutePatron = decode(path, body)?;
            check_shelf_patron(&route.patron_id)?;
            LibraryCall::Shelves(route.patron_id)
        }
        "/discover/shelf" => {
            let params: ShelfQuery = decode(path, body)?;
            check_shelf_query(&params)?;
            LibraryCall::Shelf(params)
        }
        "/discover/matches" => {
            let params: MatchQuery = decode(path, body)?;
            check_match_query(&params)?;
            LibraryCall::Matches(params)
        }
        "/library/fingerprints" => {
            let params: FingerprintQuery = decode(path, body)?;
            check_fingerprint_query(&params)?;
            LibraryCall::Fingerprints(params)
        }
        "/library/fingerprint" => {
            let params: FingerprintRead = decode(path, body)?;
            check_fingerprint_read(&params)?;
            LibraryCall::Fingerprint(params)
        }
        "/library/listings" => {
            let params: ListingQuery = decode(path, body)?;
            check_listing_query(&params)?;
            LibraryCall::Listings(params)
        }
        other => {
            return Err(PluginError::not_found(format!(
                "unknown library operation {other:?}"
            )))
        }
    })
}

/// Parses and checks a call to any of the `[bindings]` bindings.
///
/// # Returns
///
/// `None` for a path that is none of theirs.
///
/// # Errors
///
/// As [`parse_library_call`] and [`parse_activity_call`].
pub(crate) fn parse_binding_call(
    path: &str,
    body: &[u8],
) -> Option<Result<BindingCall, PluginError>> {
    if ACTIVITY_ROUTE_PATHS.contains(&path) {
        return Some(parse_activity_call(path, body).map(BindingCall::Activity));
    }
    LIBRARY_ROUTE_PATHS
        .contains(&path)
        .then(|| parse_library_call(path, body).map(BindingCall::Library))
}

/// Whether `path` is a call to one of the `[bindings]` bindings.
pub(crate) fn is_binding_path(path: &str) -> bool {
    ACTIVITY_ROUTE_PATHS.contains(&path) || LIBRARY_ROUTE_PATHS.contains(&path)
}

/// Hands a checked call to the host.
///
/// # Errors
///
/// `forbidden` when the grant does not carry the binding the call is for,
/// else the host's error.
async fn run_library_call(
    grant: &LibraryGrant,
    call: LibraryCall,
) -> Result<LibraryReply, PluginError> {
    let library = || {
        grant
            .library
            .as_ref()
            .ok_or_else(|| PluginError::forbidden("library not granted"))
    };
    let discover = || {
        grant
            .discover
            .as_ref()
            .ok_or_else(|| PluginError::forbidden("discover not granted"))
    };
    Ok(match call {
        LibraryCall::Search(params) => LibraryReply::Books(library()?.search(params).await?),
        LibraryCall::Get(params) => LibraryReply::Book(Box::new(library()?.get(params).await?)),
        LibraryCall::Names(params) => LibraryReply::Names(library()?.names(params).await?),
        LibraryCall::Downloads(params) => {
            LibraryReply::Downloads(library()?.downloads(params).await?)
        }
        LibraryCall::Request(params) => {
            LibraryReply::Asked(library()?.request_download(params).await?)
        }
        LibraryCall::Holdings(params) => LibraryReply::Holdings(library()?.holdings(params).await?),
        LibraryCall::Stores(params) => LibraryReply::StoreBooks(discover()?.search(params).await?),
        LibraryCall::Shelves(patron) => LibraryReply::Shelves(discover()?.shelves(patron).await?),
        LibraryCall::Shelf(params) => LibraryReply::StoreBooks(discover()?.shelf(params).await?),
        LibraryCall::Matches(params) => LibraryReply::Matches(discover()?.matches(params).await?),
        LibraryCall::Fingerprints(params) => {
            LibraryReply::Fingerprints(library()?.fingerprints(params).await?)
        }
        LibraryCall::Fingerprint(params) => {
            LibraryReply::Fingerprint(library()?.fingerprint(params).await?)
        }
        LibraryCall::Listings(params) => LibraryReply::Listings(library()?.listings(params).await?),
    })
}

/// Hands a checked call to the host and encodes its answer.
///
/// # Returns
///
/// The route's JSON reply body, in the answer's own ABI shape.
///
/// # Errors
///
/// `forbidden` when the grant does not carry the binding the call is for,
/// else the host's error.
pub(crate) async fn run_binding_call(
    grant: &BindingGrant,
    call: BindingCall,
) -> Result<Vec<u8>, PluginError> {
    match call {
        BindingCall::Activity(call) => {
            activity_reply_json(&run_activity_call(&grant.activity, call).await?)
        }
        BindingCall::Library(call) => {
            serde_json::to_vec(&run_library_call(&grant.library, call).await?)
        }
    }
    .map_err(|err| PluginError::internal(format!("cannot encode the answer: {err}")))
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use bookclerk_plugin_abi::PluginErrorCode;

    use super::*;

    /// One well-formed body for each path.
    const CALLS: [(&str, &str); 13] = [
        ("/library/search", r#"{"query":"tide","limit":5}"#),
        ("/library/get", r#"{"book":{"asin":"B000000001"}}"#),
        ("/library/names", r#"{"kind":"series"}"#),
        ("/library/downloads", r#"{"state":"failed"}"#),
        (
            "/library/request",
            r#"{"book":{"workId":"w1"},"forPatron":"7"}"#,
        ),
        ("/library/holdings", r#"{"patronId":"7"}"#),
        ("/discover/search", r#"{"query":"tide"}"#),
        ("/discover/shelves", r#"{"patronId":"7"}"#),
        ("/discover/shelf", r#"{"patronId":"7","shelfId":"new"}"#),
        ("/library/fingerprints", r#"{"limit":5}"#),
        (
            "/library/fingerprint",
            r#"{"digest":"00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff","offset":131072}"#,
        ),
        ("/library/listings", r#"{"limit":5}"#),
        (
            "/discover/matches",
            r#"{"patronId":"7","books":[{"title":"Tide"}],"withOffers":true}"#,
        ),
    ];

    #[test]
    fn every_operation_parses() {
        assert_eq!(CALLS.map(|(path, _)| path), LIBRARY_ROUTE_PATHS);
        for (path, body) in CALLS {
            parse_library_call(path, body.as_bytes()).expect(path);
            assert!(is_binding_path(path));
            parse_binding_call(path, body.as_bytes())
                .expect("a binding")
                .expect(path);
        }
        assert!(parse_binding_call("/library/burn", b"{}").is_none());
    }

    #[test]
    fn malformed_calls_are_refused() {
        for (path, body) in [
            ("/library/search", r#"["tide"]"#),
            ("/library/search", r#"{"forPatron":"0"}"#),
            ("/library/get", r#"{"book":{}}"#),
            ("/library/names", r#"{"kind":"shelf"}"#),
            ("/library/downloads", r#"{"state":"lost"}"#),
            ("/library/request", "{}"),
            ("/library/holdings", r#"{"limit":100000}"#),
            ("/discover/search", r#"{"query":"t"}"#),
            ("/discover/shelves", r#"{"patronId":"7","extra":1}"#),
            ("/discover/shelf", r#"{"patronId":"7"}"#),
            ("/discover/matches", r#"{"patronId":"7","books":[]}"#),
            ("/library/fingerprints", r#"{"workId":"w1","limit":201}"#),
            ("/library/fingerprint", r#"{"digest":"tide"}"#),
            ("/library/listings", r#"{"limit":201}"#),
            ("/library/burn", "{}"),
        ] {
            assert!(
                parse_library_call(path, body.as_bytes()).is_err(),
                "{path} {body}"
            );
        }
    }

    /// A grant without a binding reaches nothing.
    #[tokio::test]
    async fn a_call_needs_its_binding() {
        for (path, body) in CALLS {
            let call = parse_library_call(path, body.as_bytes()).expect(path);
            let err = run_binding_call(&BindingGrant::default(), BindingCall::Library(call))
                .await
                .expect_err("nothing granted");
            assert_eq!(err.code, PluginErrorCode::Forbidden, "{path}");
        }
    }

    /// Answers one call each, so that a reply's JSON is its ABI shape.
    struct Shelves;

    #[async_trait::async_trait(?Send)]
    impl Discover for Shelves {
        async fn search(&self, _: StoreSearch) -> bookclerk_plugin_abi::Result<StoreBookPage> {
            Ok(StoreBookPage::default())
        }

        async fn shelves(&self, _: String) -> bookclerk_plugin_abi::Result<ShelfList> {
            Ok(ShelfList::default())
        }

        async fn matches(&self, _: MatchQuery) -> bookclerk_plugin_abi::Result<BookMatches> {
            Ok(BookMatches::default())
        }

        async fn shelf(&self, _: ShelfQuery) -> bookclerk_plugin_abi::Result<StoreBookPage> {
            Ok(StoreBookPage::default())
        }
    }

    #[tokio::test]
    async fn answers_keep_their_abi_shape() {
        let grant = BindingGrant {
            library: LibraryGrant {
                library: None,
                discover: Some(Rc::new(Shelves)),
            },
            ..BindingGrant::default()
        };
        let call = BindingCall::Library(LibraryCall::Shelves("7".into()));
        let body = run_binding_call(&grant, call).await.expect("answered");
        assert_eq!(body, br#"{"shelves":[]}"#);
    }
}
