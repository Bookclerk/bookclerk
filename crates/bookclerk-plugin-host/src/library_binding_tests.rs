//! The approved scopes decide what `LIBRARY` and `DISCOVER` do, and the
//! running host does the rest.

use std::sync::Mutex;

use bookclerk_fingerprint::{Print, ALGORITHM};
use bookclerk_library::models::UserRole;
use bookclerk_library::{FileOwner, FileRole, NewBook, NewFilePrint, UnprintedFile};
use bookclerk_plugin_abi::{
    BookMatch, BookRef, BookSummary, MatchBook, PluginErrorCode, ShelfInfo, StoreBook,
};
use sha2::Digest as _;

use super::*;

/// The plugin the tests act as.
const PLUGIN: &str = "local:discord";

/// A host that answers one book more than asked when `greedy`, and records
/// the downloads asked for.
struct FakeHost {
    /// Whether it answers more than asked.
    greedy: bool,
    /// The downloads asked for.
    asked: Mutex<Vec<PluginDownload>>,
}

impl FakeHost {
    /// How many entries it answers for `page`.
    fn entries(&self, page: CheckedPage<'_>) -> usize {
        usize::try_from(page.limit).unwrap() + usize::from(self.greedy)
    }
}

#[async_trait]
impl LibraryServices for FakeHost {
    async fn public_book_url(&self, work_id: &str) -> Option<String> {
        Some(format!("https://books.example.org/books/{work_id}"))
    }

    async fn find_books(
        &self,
        _library: &LibraryStore,
        query: &str,
        _scope: Option<WorkScope>,
        page: CheckedPage<'_>,
    ) -> Result<BookPage> {
        let book = BookSummary {
            title: query.to_owned(),
            ..BookSummary::default()
        };
        Ok(BookPage {
            books: vec![book; self.entries(page)],
            cursor: None,
        })
    }

    async fn request_download(
        &self,
        _library: &LibraryStore,
        ask: PluginDownload,
    ) -> Result<DownloadAskOutcome> {
        self.asked.lock().unwrap().push(ask);
        Ok(DownloadAskOutcome::Queued)
    }

    async fn search_stores(
        &self,
        _library: &LibraryStore,
        query: &str,
        _scope: Option<WorkScope>,
        page: CheckedPage<'_>,
    ) -> Result<StoreBookPage> {
        let book = StoreBook {
            title: query.to_owned(),
            work_id: Some("held".into()),
            ..StoreBook::default()
        };
        Ok(StoreBookPage {
            books: vec![book; self.entries(page)],
            cursor: None,
        })
    }

    async fn shelves(
        &self,
        _library: &LibraryStore,
        patron: i64,
        _scope: Option<WorkScope>,
    ) -> Result<ShelfList> {
        Ok(ShelfList {
            shelves: vec![ShelfInfo {
                shelf_id: format!("shelf:{patron}"),
                title: "For you".into(),
                books: 1,
            }],
        })
    }

    async fn shelf(
        &self,
        library: &LibraryStore,
        _patron: i64,
        scope: Option<WorkScope>,
        shelf_id: &str,
        page: CheckedPage<'_>,
    ) -> Result<StoreBookPage> {
        self.search_stores(library, shelf_id, scope, page).await
    }

    async fn matches(
        &self,
        _library: &LibraryStore,
        _patron: i64,
        _scope: Option<WorkScope>,
        query: &MatchQuery,
    ) -> Result<BookMatches> {
        let mut book = BookMatch {
            known: true,
            percent: 83,
            ..BookMatch::default()
        };
        if query.with_offers {
            book.discover_url = Some("https://books.example.org/books/shop/1234".into());
        } else {
            book.held = true;
            book.library_url = self.public_book_url("held").await;
        }
        if query.radar_limit.is_some() {
            book.radar.push(bookclerk_plugin_abi::BookRadarAxis {
                name: "Fantasy".into(),
                share: 900,
                book_share: 500,
            });
        }
        let extra = usize::from(self.greedy);
        Ok(BookMatches {
            books: vec![book; query.books.len() + extra],
        })
    }
}

/// The host of the tests that ask for a well-behaved one.
fn fake() -> Option<Arc<dyn LibraryServices>> {
    Some(Arc::new(FakeHost {
        greedy: false,
        asked: Mutex::default(),
    }))
}

/// A host that answers more than asked.
fn greedy() -> Option<Arc<dyn LibraryServices>> {
    Some(Arc::new(FakeHost {
        greedy: true,
        asked: Mutex::default(),
    }))
}

/// An in-memory library with one patron and one book, and the bindings of a
/// plugin with `scopes`.
async fn bindings(scopes: &[&str]) -> (i64, HostLibrary) {
    let store = LibraryStore::from_connection(
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("memory store"),
    );
    let patron = store
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .expect("patron")
        .id;
    store
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let book = store
        .upsert_book(&NewBook::minimal("B0HELD0001", "acct", "us", "Held Book"))
        .await
        .expect("book");
    let work = store
        .work_of_holding(&book.holding_id)
        .await
        .expect("read")
        .expect("a work");
    store.refresh_library_works(&[work]).await.expect("index");
    let scopes: Vec<String> = scopes.iter().map(ToString::to_string).collect();
    let mut host = HostLibrary::new(store, PLUGIN, &scopes);
    host.services = fake;
    (patron, host)
}

/// The held book by its ASIN.
fn held() -> BookRef {
    BookRef {
        asin: Some("B0HELD0001".into()),
        ..BookRef::default()
    }
}

/// A search of the library for `query`, one book at a time.
fn words(query: Option<&str>) -> BookSearch {
    BookSearch {
        query: query.map(Into::into),
        limit: Some(1),
        ..BookSearch::default()
    }
}

/// A search of the stores, one book at a time.
fn stores() -> StoreSearch {
    StoreSearch {
        query: "wolf".into(),
        limit: Some(1),
        ..StoreSearch::default()
    }
}

/// How well one book goes with `patron`'s taste.
fn matched(patron: i64) -> MatchQuery {
    MatchQuery {
        patron_id: patron.to_string(),
        books: vec![MatchBook {
            title: "Wolf Hall".into(),
            ..MatchBook::default()
        }],
        with_offers: false,
        radar_limit: None,
    }
}

#[tokio::test]
async fn a_match_is_told_only_of_a_patron_there_is() {
    let (patron, mut host) = bindings(&["discover.matches:read"]).await;
    let answer = host.matches(matched(patron)).await.expect("a match");
    assert_eq!(answer.books[0].percent, 83);
    let err = host.matches(matched(patron + 1)).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::NotFound);
    host.services = greedy;
    let err = host.matches(matched(patron)).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Internal, "one book too many");
    host.services = || None;
    let err = host.matches(matched(patron)).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Unavailable);
}

#[tokio::test]
async fn a_binding_needs_a_scope_of_its_own() {
    for (scope, library, discover) in [
        ("patrons:read", false, false),
        ("library.books:read", true, false),
        ("library.downloads:write", true, false),
        ("library.holdings:read", true, false),
        ("library.fingerprints:read", true, false),
        ("library.listings:read", true, false),
        ("discover.search:read", false, true),
        ("discover.shelves:read", false, true),
        ("discover.matches:read", false, true),
    ] {
        let (_, host) = bindings(&[scope]).await;
        assert_eq!(host.library().is_some(), library, "{scope}");
        assert_eq!(host.discover().is_some(), discover, "{scope}");
    }
}

/// Every call but those `approved` lets through is `forbidden`.
async fn only_allows(approved: &str) -> Vec<&'static str> {
    let (patron, host) = bindings(&[approved]).await;
    let mut allowed = Vec::new();
    let mut note = |call, err: Option<PluginError>| match err {
        None => allowed.push(call),
        Some(err) => assert_eq!(err.code, PluginErrorCode::Forbidden, "{call}: {err:?}"),
    };
    note("search", Library::search(&host, words(None)).await.err());
    let lookup = BookLookup {
        book: held(),
        for_patron: None,
    };
    note("get", host.get(lookup).await.err());
    note("names", host.names(NameQuery::default()).await.err());
    note(
        "downloads",
        host.downloads(DownloadQuery::default()).await.err(),
    );
    let ask = DownloadAsk {
        book: held(),
        for_patron: None,
    };
    note("request", host.request_download(ask).await.err());
    note(
        "holdings",
        host.holdings(HoldingQuery::default()).await.err(),
    );
    note(
        "fingerprints",
        host.fingerprints(FingerprintQuery::default()).await.err(),
    );
    // The library stores none, so an approved read finds nothing.
    let read = host.fingerprint(FingerprintRead {
        digest: "0".repeat(64),
        offset: 0,
    });
    let missing = |err: &PluginError| err.code != PluginErrorCode::NotFound;
    note("fingerprint", read.await.err().filter(missing));
    note(
        "listings",
        host.listings(ListingQuery::default()).await.err(),
    );
    note("stores", Discover::search(&host, stores()).await.err());
    note("shelves", host.shelves(patron.to_string()).await.err());
    let shelf = ShelfQuery {
        patron_id: patron.to_string(),
        shelf_id: "a".into(),
        ..ShelfQuery::default()
    };
    note("shelf", host.shelf(shelf).await.err());
    note("matches", host.matches(matched(patron)).await.err());
    allowed
}

#[tokio::test]
async fn each_call_needs_its_own_scope() {
    for (scope, calls) in [
        ("library.books:read", vec!["search", "get", "names"]),
        ("library.downloads:read", vec!["downloads"]),
        ("library.downloads:write", vec!["request"]),
        ("library.holdings:read", vec!["holdings"]),
        (
            "library.fingerprints:read",
            vec!["fingerprints", "fingerprint"],
        ),
        ("library.listings:read", vec!["listings"]),
        ("discover.search:read", vec!["stores"]),
        ("discover.shelves:read", vec!["shelves", "shelf"]),
        ("discover.matches:read", vec!["matches"]),
    ] {
        assert_eq!(only_allows(scope).await, calls, "{scope}");
    }
}

#[tokio::test]
async fn one_patrons_holdings_need_the_scope_that_says_who() {
    let of_patron = |patron: i64| HoldingQuery {
        patron_id: Some(patron.to_string()),
        ..HoldingQuery::default()
    };
    let (patron, host) = bindings(&["library.holdings:read"]).await;
    let err = host.holdings(of_patron(patron)).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Forbidden);
    assert!(err.message.contains(HOLDING_IDENTITY_SCOPE), "{err:?}");
    let all = host.holdings(HoldingQuery::default()).await.expect("all");
    assert_eq!(all.holdings.len(), 1);
    let (patron, host) = bindings(&["library.holdings:read", HOLDING_IDENTITY_SCOPE]).await;
    let theirs = host.holdings(of_patron(patron)).await.expect("theirs");
    assert!(theirs.holdings.is_empty());
}

#[tokio::test]
async fn a_listing_names_its_store_only_by_a_public_package() {
    let (_, host) = bindings(&["library.listings:read"]).await;
    let page = host.listings(ListingQuery::default()).await;
    let page = page.expect("page");
    let [listing] = page.listings.as_slice() else {
        panic!("one listing: {page:?}");
    };
    assert_eq!(listing.title, "Held Book");
    // The test's store has no plugin key anyone could look up.
    assert_eq!(listing.source_package, None);
    let shipped = "platform:bookclerk/bookclerk-plugin-source-audible";
    assert_eq!(
        public_package(shipped).as_deref(),
        Some("bookclerk/bookclerk-plugin-source-audible")
    );
    assert_eq!(public_package("path:file:///home/me/shop"), None);
}

/// Stores `print` for a new file `key` of the held book, under `algorithm`,
/// with `segments` in place of its own when given.
async fn store_print(
    host: &HostLibrary,
    key: &str,
    print: &Print,
    algorithm: &str,
    segments: Option<Vec<Vec<u8>>>,
) -> String {
    let edition = host.get(BookLookup {
        book: held(),
        for_patron: None,
    });
    let edition = edition.await.expect("the book").editions[0]
        .edition_id
        .clone();
    let owner = FileOwner::Edition(edition);
    host.store
        .record_edition_file("local", key, &owner, FileRole::Audio)
        .await
        .expect("record");
    let written_at = host
        .store
        .unprobed_audio_files(&["local".into()], "9999-01-01T00:00:00Z", None, 10)
        .await
        .expect("files")
        .into_iter()
        .find(|file| file.storage_key == key)
        .expect("the file")
        .written_at;
    let file = UnprintedFile {
        destination: "local".into(),
        storage_key: key.into(),
        owner,
        written_at,
    };
    let digest = hex::encode(print.digest());
    let segments = segments.unwrap_or_else(|| print.segments());
    let stored = host
        .store
        .store_file_fingerprint(
            &file,
            &NewFilePrint {
                algorithm,
                hashes: u64::try_from(print.hashes().len()).unwrap(),
                duration_ms: 1_000,
                digest: &digest,
                segments: &segments,
            },
        )
        .await
        .expect("store");
    assert!(stored);
    digest
}

/// A print of `count` unlike hashes.
fn print_of(count: u32, seed: u32) -> Print {
    Print::from_hashes(
        (0..count)
            .map(|n| (n + seed).wrapping_mul(2_654_435_761))
            .collect(),
    )
}

#[tokio::test]
async fn a_fingerprint_is_read_in_stretches_that_hash_to_its_digest() {
    let (_, host) = bindings(&["library.fingerprints:read", "library.books:read"]).await;
    let print = print_of(40_000, 1);
    let digest = store_print(&host, "A/A.m4b", &print, ALGORITHM, None).await;
    let page = host.fingerprints(FingerprintQuery::default()).await;
    let page = page.expect("page");
    assert_eq!(page.copies.len(), 1);
    let file = &page.copies[0].files[0];
    assert_eq!(
        (file.digest.as_str(), file.hashes),
        (digest.as_str(), 40_000)
    );

    let mut bytes = Vec::new();
    loop {
        let read = host.fingerprint(FingerprintRead {
            digest: digest.clone(),
            offset: u32::try_from(bytes.len()).unwrap(),
        });
        let read = read.await.expect("read");
        assert_eq!(read.size, 160_001);
        if read.bytes.is_empty() {
            break;
        }
        bytes.extend(read.bytes);
    }
    assert_eq!(bytes.len(), 160_001);
    assert_eq!(hex::encode(sha2::Sha256::digest(&bytes)), digest);
}

#[tokio::test]
async fn a_fingerprint_that_cannot_be_read_is_an_error() {
    let (_, host) = bindings(&["library.fingerprints:read", "library.books:read"]).await;
    let read = |digest: String| {
        let host = &host;
        async move {
            let read = host.fingerprint(FingerprintRead { digest, offset: 0 });
            read.await.unwrap_err().code
        }
    };
    assert_eq!(read("A".repeat(64)).await, PluginErrorCode::InvalidParams);
    let other = print_of(10, 1);
    let other = store_print(&host, "A/other.m4b", &other, "chromaprint-9", None).await;
    assert_eq!(read(other).await, PluginErrorCode::NotFound);
    let damaged = print_of(10, 2);
    let segments = Some(vec![vec![1, 2, 3]]);
    let damaged = store_print(&host, "A/damaged.m4b", &damaged, ALGORITHM, segments).await;
    assert_eq!(read(damaged).await, PluginErrorCode::Internal);
}

#[tokio::test]
async fn a_download_is_asked_for_the_book_the_library_found() {
    static HOST: std::sync::OnceLock<Arc<FakeHost>> = std::sync::OnceLock::new();
    let recorder = HOST.get_or_init(|| {
        Arc::new(FakeHost {
            greedy: false,
            asked: Mutex::default(),
        })
    });
    let (patron, mut host) = bindings(&["library.downloads:write"]).await;
    host.services = || {
        HOST.get()
            .map(|host| Arc::clone(host) as Arc<dyn LibraryServices>)
    };
    let asked = host
        .request_download(DownloadAsk {
            book: held(),
            for_patron: Some(patron.to_string()),
        })
        .await
        .expect("asked");
    assert_eq!(asked.outcome, DownloadAskOutcome::Queued);
    let unknown = host
        .request_download(DownloadAsk {
            book: BookRef {
                asin: Some("B0MISSING1".into()),
                ..BookRef::default()
            },
            for_patron: None,
        })
        .await
        .unwrap_err();
    assert_eq!(unknown.code, PluginErrorCode::NotFound);
    let recorded = recorder.asked.lock().unwrap();
    let [ask] = recorded.as_slice() else {
        panic!("one download: {recorded:?}");
    };
    assert_eq!(ask.plugin_key, PLUGIN);
    assert_eq!(ask.patron, Some(patron));
    assert!(!ask.book.work_id.is_empty());
}

#[tokio::test]
async fn the_calls_of_the_running_host_need_one() {
    let scopes = [
        "library.books:read",
        "discover.search:read",
        "discover.shelves:read",
    ];
    let (patron, mut host) = bindings(&scopes).await;
    let found = Library::search(&host, words(Some("wolf")))
        .await
        .expect("found");
    assert_eq!(found.books[0].title, "wolf");
    host.services = || None;
    // Walking the books needs only the library.
    let walked = Library::search(&host, words(None)).await.expect("walked");
    assert_eq!(walked.books[0].title, "Held Book");
    for err in [
        Library::search(&host, words(Some("wolf"))).await.err(),
        Discover::search(&host, stores()).await.err(),
        host.shelves(patron.to_string()).await.err(),
    ] {
        assert_eq!(err.unwrap().code, PluginErrorCode::Unavailable);
    }
}

#[tokio::test]
async fn a_page_with_more_than_asked_never_reaches_the_plugin() {
    let (_, mut host) = bindings(&["library.books:read", "discover.search:read"]).await;
    host.services = greedy;
    for err in [
        Library::search(&host, words(Some("wolf"))).await.err(),
        Discover::search(&host, stores()).await.err(),
    ] {
        assert_eq!(err.unwrap().code, PluginErrorCode::Internal);
    }
}

#[tokio::test]
async fn a_discover_link_needs_the_same_books_approval_as_a_holding() {
    for (scopes, expected) in [
        (vec!["discover.matches:read"], None),
        (
            vec!["discover.matches:read", "library.books:read"],
            Some("https://books.example.org/books/shop/1234"),
        ),
    ] {
        let (patron, host) = bindings(&scopes).await;
        let mut ask = matched(patron);
        ask.with_offers = true;
        ask.radar_limit = Some(1);
        let answer = host.matches(ask).await.unwrap();
        assert!(!answer.books[0].held);
        assert_eq!(answer.books[0].library_url, None);
        assert_eq!(answer.books[0].discover_url.as_deref(), expected);
        assert_eq!(answer.books[0].radar.len(), usize::from(expected.is_some()));
        let ordinary = host.matches(matched(patron)).await.unwrap();
        assert!(ordinary.books[0].radar.is_empty());
    }
}

#[tokio::test]
async fn public_book_links_are_private_to_a_patrons_approved_books_binding() {
    let (patron, host) = bindings(&["discover.matches:read"]).await;
    let matched_book = host.matches(matched(patron)).await.unwrap();
    assert_eq!(matched_book.books[0].library_url, None);
    let (patron, host) = bindings(&["discover.matches:read", "library.books:read"]).await;
    let matched_book = host.matches(matched(patron)).await.unwrap();
    assert_eq!(
        matched_book.books[0].library_url.as_deref(),
        Some("https://books.example.org/books/held")
    );
    let book = host
        .get(BookLookup {
            book: held(),
            for_patron: None,
        })
        .await
        .unwrap();
    assert_eq!(book.library_url, None);
    let book = host
        .get(BookLookup {
            book: held(),
            for_patron: Some(patron.to_string()),
        })
        .await
        .unwrap();
    assert_eq!(
        book.library_url,
        Some(format!("https://books.example.org/books/{}", book.work_id))
    );
}

#[tokio::test]
async fn a_store_book_says_the_library_knows_it_only_with_the_scope_for_books() {
    for (scopes, work_id) in [
        (vec!["discover.search:read", "discover.shelves:read"], None),
        (
            vec![
                "discover.search:read",
                "discover.shelves:read",
                "library.books:read",
            ],
            Some("held"),
        ),
    ] {
        let (patron, host) = bindings(&scopes).await;
        let found = Discover::search(&host, stores()).await.expect("found");
        let shelf = ShelfQuery {
            patron_id: patron.to_string(),
            shelf_id: "a".into(),
            limit: Some(1),
            ..ShelfQuery::default()
        };
        let shelved = host.shelf(shelf).await.expect("shelf");
        for page in [found, shelved] {
            assert_eq!(page.books[0].work_id.as_deref(), work_id, "{scopes:?}");
        }
    }
}

#[tokio::test]
async fn calls_are_counted_before_they_are_judged() {
    let (_, host) = bindings(&["library.books:read"]).await;
    let last = |calls: u32| calls - 1;
    for call in 0..=LIBRARY_CALLS_PER_MINUTE {
        let err = host.downloads(DownloadQuery::default()).await.unwrap_err();
        let spent = call > last(LIBRARY_CALLS_PER_MINUTE);
        assert_eq!(err.code == PluginErrorCode::RateLimited, spent, "{call}");
    }
    for call in 0..=DISCOVER_CALLS_PER_MINUTE {
        let err = Discover::search(&host, stores()).await.unwrap_err();
        let spent = call > last(DISCOVER_CALLS_PER_MINUTE);
        assert_eq!(err.code == PluginErrorCode::RateLimited, spent, "{call}");
    }
}
