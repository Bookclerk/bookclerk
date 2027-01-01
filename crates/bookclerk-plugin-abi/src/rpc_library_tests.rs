//! The `LIBRARY` and `DISCOVER` bindings over Cap'n Proto.

use std::cell::RefCell;

use super::*;
use crate::generated::{
    AudioFingerprint, BookMatch, BookOffer, BookRef, BookSummary, DownloadAskOutcome,
    DownloadEntry, DownloadFilter, DownloadState, EditionListing, FingerprintedCopy, HoldingEntry,
    LibraryName, MatchBook, ShelfInfo, StoreBook, StoreListing,
};
use crate::{LibraryNameKind, PluginErrorCode};

/// The digest of the one fingerprint [`Recording`] has.
const DIGEST: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

/// Answers every call with `entries` entries and notes what it was asked.
#[derive(Default)]
struct Recording {
    /// How many entries a page holds.
    entries: usize,
    /// The calls that reached it.
    calls: RefCell<Vec<String>>,
}

impl Recording {
    /// Notes a call.
    fn note(&self, call: impl Into<String>) {
        self.calls.borrow_mut().push(call.into());
    }

    /// A page of store books.
    fn store_books(&self) -> StoreBookPage {
        let book = StoreBook {
            title: "Tide Clock".into(),
            listings: vec![StoreListing {
                plugin_key: "platform:bookclerk/source-libro".into(),
                product_id: "9780000000002".into(),
            }],
            ..StoreBook::default()
        };
        StoreBookPage {
            books: vec![book; self.entries],
            ..StoreBookPage::default()
        }
    }
}

#[async_trait::async_trait(?Send)]
impl Library for Recording {
    async fn search(&self, params: BookSearch) -> Result<BookPage> {
        self.note(format!("search {:?} {:?}", params.query, params.for_patron));
        let book = BookSummary {
            work_id: "w1".into(),
            title: "Tide Clock".into(),
            ..BookSummary::default()
        };
        Ok(BookPage {
            books: vec![book; self.entries],
            cursor: Some("next".into()),
        })
    }

    async fn get(&self, params: BookLookup) -> Result<LibraryBook> {
        self.note(format!("get {:?}", params.book.asin));
        Ok(LibraryBook {
            work_id: "w1".into(),
            title: "Tide Clock".into(),
            ..LibraryBook::default()
        })
    }

    async fn names(&self, params: NameQuery) -> Result<NamePage> {
        self.note(format!("names {:?}", params.kind));
        let name = LibraryName {
            kind: params.kind,
            id: "n1".into(),
            name: "Riley Marsh".into(),
        };
        Ok(NamePage {
            names: vec![name; self.entries],
            cursor: None,
        })
    }

    async fn downloads(&self, params: DownloadQuery) -> Result<DownloadPage> {
        self.note(format!("downloads {:?}", params.state));
        let entry = DownloadEntry {
            edition_id: "e1".into(),
            state: DownloadState::Failed,
            ..DownloadEntry::default()
        };
        Ok(DownloadPage {
            downloads: vec![entry; self.entries],
            cursor: None,
        })
    }

    async fn request_download(&self, params: DownloadAsk) -> Result<DownloadAsked> {
        self.note(format!("request {:?}", params.for_patron));
        Ok(DownloadAsked {
            outcome: DownloadAskOutcome::Queued,
        })
    }

    async fn holdings(&self, params: HoldingQuery) -> Result<HoldingPage> {
        self.note(format!("holdings {:?}", params.patron_id));
        let entry = HoldingEntry {
            edition_id: "e1".into(),
            ..HoldingEntry::default()
        };
        Ok(HoldingPage {
            holdings: vec![entry; self.entries],
            cursor: None,
        })
    }

    async fn fingerprints(&self, params: FingerprintQuery) -> Result<FingerprintPage> {
        self.note(format!("fingerprints {:?}", params.cursor));
        let copy = FingerprintedCopy {
            edition_id: "e1".into(),
            files: vec![AudioFingerprint {
                digest: DIGEST.into(),
                hashes: 2,
                ..AudioFingerprint::default()
            }],
            ..FingerprintedCopy::default()
        };
        Ok(FingerprintPage {
            copies: vec![copy; self.entries],
            cursor: None,
        })
    }

    async fn listings(&self, params: ListingQuery) -> Result<ListingPage> {
        self.note(format!("listings {:?}", params.cursor));
        let listing = EditionListing {
            edition_id: "e1".into(),
            title: "Tide".into(),
            narrators: vec!["Ned".into()],
            ..EditionListing::default()
        };
        Ok(ListingPage {
            listings: vec![listing; self.entries],
            cursor: None,
        })
    }

    async fn fingerprint(&self, params: FingerprintRead) -> Result<FingerprintBytes> {
        self.note(format!("fingerprint {}", params.offset));
        Ok(FingerprintBytes {
            bytes: vec![1; 2],
            size: 9,
        })
    }
}

#[async_trait::async_trait(?Send)]
impl Discover for Recording {
    async fn search(&self, params: StoreSearch) -> Result<StoreBookPage> {
        self.note(format!("stores {}", params.query));
        Ok(self.store_books())
    }

    async fn shelves(&self, patron_id: String) -> Result<ShelfList> {
        self.note(format!("shelves {patron_id}"));
        Ok(ShelfList {
            shelves: vec![ShelfInfo {
                shelf_id: "new".into(),
                title: "New for you".into(),
                books: 3,
            }],
        })
    }

    async fn shelf(&self, params: ShelfQuery) -> Result<StoreBookPage> {
        self.note(format!("shelf {}", params.shelf_id));
        Ok(self.store_books())
    }

    async fn matches(&self, params: MatchQuery) -> Result<BookMatches> {
        self.note(format!("matches {}", params.patron_id));
        Ok(BookMatches {
            books: vec![a_match(); self.entries],
        })
    }
}

/// How the book of [`matched`] goes with a patron.
fn a_match() -> BookMatch {
    BookMatch {
        known: true,
        percent: 83,
        held: false,
        offers: vec![BookOffer {
            plugin_key: "bookclerk:shop".into(),
            price_cents: 1499,
            currency: "USD".into(),
            url: Some("https://shop.example/tide".into()),
            audience: Some("member".into()),
            credits: Some(1),
            observed_at: Some("2026-12-21T10:00:00Z".into()),
        }],
        sample_url: Some("https://shop.example/tide.mp3".into()),
        library_url: None,
        discover_url: Some("https://books.example.org/books/shop/tide".into()),
        radar: vec![crate::BookRadarAxis {
            name: "Fantasy".into(),
            share: 900,
            book_share: 600,
        }],
    }
}

/// An ask about one book, and where it is sold.
fn matched() -> MatchQuery {
    MatchQuery {
        patron_id: "7".into(),
        books: vec![MatchBook {
            isbn: Some("9780000000002".into()),
            title: "The Tide Clock".into(),
            genres: Some("Fantasy".into()),
            ..MatchBook::default()
        }],
        with_offers: true,
        radar_limit: Some(1),
    }
}

/// A read of the one fingerprint from `offset`.
fn read(offset: u32) -> FingerprintRead {
    FingerprintRead {
        digest: DIGEST.into(),
        offset,
    }
}

/// A host whose pages hold `entries` entries, with a guest's view of it.
fn host(entries: usize) -> (Arc<Recording>, LibraryClient, DiscoverClient) {
    let host = Arc::new(Recording {
        entries,
        ..Recording::default()
    });
    let library = LibraryClient::new(capnp_rpc::new_client(LibraryServer {
        inner: Arc::clone(&host) as Arc<dyn Library>,
    }));
    let discover = DiscoverClient::new(capnp_rpc::new_client(DiscoverServer {
        inner: Arc::clone(&host) as Arc<dyn Discover>,
    }));
    (host, library, discover)
}

/// The book every lookup names.
fn book() -> BookRef {
    BookRef {
        asin: Some("B000000001".into()),
        ..BookRef::default()
    }
}

/// A search of the stores for `limit` books.
fn stores(limit: u32) -> StoreSearch {
    StoreSearch {
        query: "tide".into(),
        limit: Some(limit),
        ..StoreSearch::default()
    }
}

/// A look at `limit` books of one shelf.
fn shelf(limit: u32) -> ShelfQuery {
    ShelfQuery {
        patron_id: "7".into(),
        shelf_id: "new".into(),
        limit: Some(limit),
        ..ShelfQuery::default()
    }
}

#[tokio::test(flavor = "current_thread")]
async fn guest_calls_reach_the_host_binding() {
    let (host, library, discover) = host(1);
    let page = library
        .search(BookSearch {
            query: Some("tide".into()),
            for_patron: Some("7".into()),
            ..BookSearch::default()
        })
        .await
        .expect("search");
    assert_eq!(page.cursor.as_deref(), Some("next"));
    assert_eq!(page.books[0].title, "Tide Clock");
    let found = library
        .get(BookLookup {
            book: book(),
            for_patron: None,
        })
        .await
        .expect("get");
    assert_eq!(found.work_id, "w1");
    let names = library
        .names(NameQuery {
            kind: LibraryNameKind::Narrator,
            ..NameQuery::default()
        })
        .await
        .expect("names");
    assert_eq!(names.names[0].name, "Riley Marsh");
    let downloads = library
        .downloads(DownloadQuery {
            state: DownloadFilter::Failed,
            ..DownloadQuery::default()
        })
        .await
        .expect("downloads");
    assert_eq!(downloads.downloads[0].state, DownloadState::Failed);
    let asked = library
        .request_download(DownloadAsk {
            book: book(),
            for_patron: Some("7".into()),
        })
        .await
        .expect("request");
    assert_eq!(asked.outcome, DownloadAskOutcome::Queued);
    let holdings = library
        .holdings(HoldingQuery::default())
        .await
        .expect("holdings");
    assert_eq!(holdings.holdings[0].edition_id, "e1");
    let copies = library
        .fingerprints(FingerprintQuery::default())
        .await
        .expect("fingerprints");
    assert_eq!(copies.copies[0].files[0].digest, DIGEST);
    let print = library
        .fingerprint(read(7))
        .await
        .expect("a fingerprint's end");
    assert_eq!((print.bytes.len(), print.size), (2, 9));
    let listings = library
        .listings(ListingQuery::default())
        .await
        .expect("listings");
    assert_eq!(listings.listings[0].narrators, ["Ned"]);
    let found = discover.search(stores(1)).await.expect("stores");
    assert_eq!(found.books[0].listings[0].product_id, "9780000000002");
    let shelves = discover.shelves("7".into()).await.expect("shelves");
    assert_eq!(shelves.shelves[0].books, 3);
    assert_eq!(discover.shelf(shelf(1)).await.expect("shelf"), found);
    let matches = discover.matches(matched()).await.expect("matches");
    assert_eq!(matches.books, [a_match()]);
    assert_eq!(
        *host.calls.borrow(),
        [
            "search Some(\"tide\") Some(\"7\")",
            "get Some(\"B000000001\")",
            "names Narrator",
            "downloads Failed",
            "request Some(\"7\")",
            "holdings None",
            "fingerprints None",
            "fingerprint 7",
            "listings None",
            "stores tide",
            "shelves 7",
            "shelf new",
            "matches 7",
        ]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn both_sides_refuse_what_the_checks_refuse() {
    let (host, library, discover) = host(1);
    let refused = library
        .get(BookLookup::default())
        .await
        .expect_err("no book");
    assert_eq!(refused.code, PluginErrorCode::InvalidParams);
    let refused = library
        .fingerprint(FingerprintRead::default())
        .await
        .expect_err("no digest");
    assert_eq!(refused.code, PluginErrorCode::InvalidParams);
    let refused = discover.shelves("0".into()).await.expect_err("nobody");
    assert_eq!(refused.code, PluginErrorCode::InvalidParams);
    let refused = discover
        .matches(MatchQuery::default())
        .await
        .expect_err("nobody");
    assert_eq!(refused.code, PluginErrorCode::InvalidParams);

    // Raw capabilities skip the guest-side checks, so only the server's own
    // apply.
    let mut req = library.client.request_download_request();
    write_download_ask(req.get().init_params(), &DownloadAsk::default()).expect("write");
    let reply = req.send().promise.await.expect("reply");
    let refused = read_download_ask_reply(reply.get().unwrap().get_result().unwrap())
        .expect("decodes")
        .expect_err("refused");
    assert_eq!(refused.code, PluginErrorCode::InvalidParams);
    let mut req = discover.client.shelves_request();
    req.get().set_patron_id("riley");
    let reply = req.send().promise.await.expect("reply");
    let refused = read_shelf_list_reply(reply.get().unwrap().get_result().unwrap())
        .expect("decodes")
        .expect_err("refused");
    assert_eq!(refused.code, PluginErrorCode::InvalidParams);
    assert!(host.calls.borrow().is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn a_page_over_its_limit_never_leaves_the_host() {
    let (_, library, discover) = host(2);
    let limit = Some(1);
    let refused = [
        library
            .search(BookSearch {
                limit,
                ..BookSearch::default()
            })
            .await
            .map(drop),
        library
            .names(NameQuery {
                limit,
                ..NameQuery::default()
            })
            .await
            .map(drop),
        library
            .downloads(DownloadQuery {
                state: DownloadFilter::All,
                limit,
                ..DownloadQuery::default()
            })
            .await
            .map(drop),
        // Failed entries are no answer to a question about queued ones.
        library
            .downloads(DownloadQuery {
                state: DownloadFilter::Queued,
                ..DownloadQuery::default()
            })
            .await
            .map(drop),
        library
            .holdings(HoldingQuery {
                limit,
                ..HoldingQuery::default()
            })
            .await
            .map(drop),
        library
            .fingerprints(FingerprintQuery {
                limit,
                ..FingerprintQuery::default()
            })
            .await
            .map(drop),
        library
            .listings(ListingQuery {
                limit,
                ..ListingQuery::default()
            })
            .await
            .map(drop),
        // The last byte is at 8, so two bytes cannot start there.
        library.fingerprint(read(8)).await.map(drop),
        discover.search(stores(1)).await.map(drop),
        discover.shelf(shelf(1)).await.map(drop),
        discover.matches(matched()).await.map(drop),
    ];
    for (call, outcome) in refused.into_iter().enumerate() {
        let err = outcome.expect_err("too many entries");
        assert_eq!(err.code, PluginErrorCode::Internal, "call {call}");
    }
}
