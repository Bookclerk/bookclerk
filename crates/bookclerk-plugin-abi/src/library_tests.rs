//! What the `LIBRARY` and `DISCOVER` checks let through.

use super::*;
use crate::generated::{
    AudioFingerprint, BookMatch, BookOffer, BookRef, DownloadEntry, EditionListing,
    FingerprintedCopy, HoldingEntry, MatchBook,
};
use crate::{PluginErrorCode, MAX_ACTIVITY_PAGE};

/// `text` as an optional field.
fn some(text: &str) -> Option<String> {
    Some(text.to_owned())
}

/// The code a refused check answers.
fn code<T: std::fmt::Debug>(result: Result<T>) -> PluginErrorCode {
    result.expect_err("refused").code
}

#[test]
fn a_search_is_trimmed_and_a_blank_one_walks_every_book() {
    let ask = |query: Option<String>| BookSearch {
        query,
        ..BookSearch::default()
    };
    let words = ask(some("  tide clock "));
    let checked = check_book_search(&words).expect("words");
    assert_eq!(checked.query, Some("tide clock"));
    assert_eq!(checked.page.limit, MAX_ACTIVITY_PAGE);
    for blank in [None, some(""), some("  ")] {
        let blank = ask(blank);
        assert_eq!(check_book_search(&blank).expect("blank").query, None);
    }
    for bad in ["a\u{7}b".to_owned(), "x".repeat(257)] {
        assert_eq!(
            code(check_book_search(&ask(Some(bad)))),
            PluginErrorCode::InvalidParams
        );
    }
}

#[test]
fn a_patron_is_named_one_way_on_every_lookup() {
    for bad in ["0", "07", "-1", " 7", "riley"] {
        let patron = some(bad);
        let invalid = [
            code(check_book_search(&BookSearch {
                for_patron: patron.clone(),
                ..BookSearch::default()
            })),
            code(check_name_query(&NameQuery {
                for_patron: patron.clone(),
                ..NameQuery::default()
            })),
            code(check_book_lookup(&BookLookup {
                book: BookRef {
                    work_id: some("w1"),
                    ..BookRef::default()
                },
                for_patron: patron.clone(),
            })),
            code(check_holding_query(&HoldingQuery {
                patron_id: patron.clone(),
                ..HoldingQuery::default()
            })),
            code(check_store_search(&StoreSearch {
                query: "tide".into(),
                for_patron: patron.clone(),
                ..StoreSearch::default()
            })),
            code(check_shelf_patron(bad)),
        ];
        assert_eq!(invalid, [PluginErrorCode::InvalidParams; 6], "{bad}");
    }
}

#[test]
fn pages_stay_within_their_limits() {
    let downloads = |limit, cursor: Option<String>| DownloadQuery {
        limit: Some(limit),
        cursor,
        ..DownloadQuery::default()
    };
    let most = downloads(MAX_ACTIVITY_PAGE, None);
    assert_eq!(
        check_download_query(&most).expect("the most").1.limit,
        MAX_ACTIVITY_PAGE
    );
    assert_eq!(
        code(check_download_query(&downloads(
            MAX_ACTIVITY_PAGE + 1,
            None
        ))),
        PluginErrorCode::InvalidParams
    );
    assert_eq!(
        code(check_download_query(&downloads(1, some("a b")))),
        PluginErrorCode::InvalidCursor
    );
    let shelf = |limit| ShelfQuery {
        patron_id: "7".into(),
        shelf_id: "new".into(),
        limit,
        ..ShelfQuery::default()
    };
    let whole = shelf(None);
    assert_eq!(
        check_shelf_query(&whole).expect("whole").page.limit,
        MAX_STORE_BOOK_PAGE
    );
    assert_eq!(
        code(check_shelf_query(&shelf(Some(MAX_STORE_BOOK_PAGE + 1)))),
        PluginErrorCode::InvalidParams
    );
}

#[test]
fn a_store_search_needs_two_bytes() {
    for (query, ok) in [("a", false), (" a ", false), ("ab", true), ("é", true)] {
        let ask = StoreSearch {
            query: query.into(),
            ..StoreSearch::default()
        };
        assert_eq!(check_store_search(&ask).is_ok(), ok, "{query:?}");
    }
}

#[test]
fn a_download_page_holds_only_what_was_asked_for() {
    let page = |state| DownloadPage {
        downloads: vec![DownloadEntry {
            edition_id: "e1".into(),
            state,
            ..DownloadEntry::default()
        }],
        cursor: None,
    };
    let states = [
        (DownloadFilter::Queued, DownloadState::Queued),
        (DownloadFilter::Downloading, DownloadState::Downloading),
        (DownloadFilter::Acquired, DownloadState::Acquired),
        (DownloadFilter::Failed, DownloadState::Failed),
    ];
    for (filter, state) in states {
        for (_, other) in states {
            assert_eq!(
                check_download_page(&page(other), filter, 1).is_ok(),
                other == state
            );
        }
        check_download_page(&page(state), DownloadFilter::All, 1).expect("all");
        assert_eq!(
            code(check_download_page(&page(state), filter, 0)),
            PluginErrorCode::Internal
        );
    }
}

#[test]
fn a_holding_names_nobody_without_the_identity_scope() {
    let page = HoldingPage {
        holdings: vec![HoldingEntry {
            patron_id: some("7"),
            edition_id: "e1".into(),
            ..HoldingEntry::default()
        }],
        cursor: None,
    };
    check_holding_page(&page, 1, true).expect("with identity");
    assert_eq!(
        code(check_holding_page(&page, 1, false)),
        PluginErrorCode::Internal
    );
}

#[test]
fn a_fingerprint_is_named_by_its_digest() {
    let digest = "0123456789abcdef".repeat(4);
    let read = |digest: &str| FingerprintRead {
        digest: digest.into(),
        offset: 0,
    };
    check_fingerprint_read(&read(&digest)).expect("a digest");
    for bad in ["", &digest[1..], &digest.to_uppercase(), &"g".repeat(64)] {
        assert_eq!(
            code(check_fingerprint_read(&read(bad))),
            PluginErrorCode::InvalidParams,
            "{bad}"
        );
    }
}

#[test]
fn a_fingerprinted_copy_has_its_files() {
    let file = |digest: &str| AudioFingerprint {
        digest: digest.into(),
        ..AudioFingerprint::default()
    };
    let page = |files: Vec<AudioFingerprint>| FingerprintPage {
        copies: vec![FingerprintedCopy {
            files,
            ..FingerprintedCopy::default()
        }],
        cursor: None,
    };
    let digest = "ab".repeat(32);
    let most = length(MAX_FINGERPRINT_FILES);
    check_fingerprint_page(&page(vec![file(&digest); most]), 1).expect("the most files");
    for bad in [
        page(Vec::new()),
        page(vec![file(&digest); most + 1]),
        page(vec![file(&digest), file("ab")]),
    ] {
        assert_eq!(
            code(check_fingerprint_page(&bad, 1)),
            PluginErrorCode::Internal
        );
    }
    assert_eq!(
        code(check_fingerprint_page(&page(vec![file(&digest)]), 0)),
        PluginErrorCode::Internal
    );
}

#[test]
fn a_listing_never_says_where_a_plugin_is_installed() {
    let page = |package: Option<&str>| ListingPage {
        listings: vec![EditionListing {
            edition_id: "e1".into(),
            title: "Tide".into(),
            source_package: package.map(Into::into),
            ..EditionListing::default()
        }],
        cursor: None,
    };
    for package in [
        None,
        Some("bookclerk/bookclerk-plugin-source-audible"),
        Some("npm/@me/shop"),
        Some("npm/shop"),
        Some("cargo/shop"),
        Some("pypi/shop"),
    ] {
        check_listing_page(&page(package), 1).expect("a public package");
    }
    for package in [
        "",
        "shop",
        "npm/",
        "cargo/me/shop",
        "npm/a/b/c",
        "path/file:",
        "path:file:///home/me/shop",
        "npm/https://registry.example#shop",
        "cargo/C:\\shop",
    ] {
        assert_eq!(
            code(check_listing_page(&page(Some(package)), 1)),
            PluginErrorCode::Internal,
            "{package}"
        );
    }
    let mut untitled = page(None);
    untitled.listings[0].title.clear();
    let mut nameless = page(None);
    nameless.listings[0].edition_id.clear();
    for (bad, asked) in [(page(None), 0), (untitled, 1), (nameless, 1)] {
        assert_eq!(
            code(check_listing_page(&bad, asked)),
            PluginErrorCode::Internal
        );
    }
}

#[test]
fn a_fingerprint_ends_where_it_says() {
    let answer = |bytes: u32, size: u32| FingerprintBytes {
        bytes: vec![0; length(bytes)],
        size,
    };
    let most = MAX_FINGERPRINT_READ_BYTES;
    for (bytes, size, offset, ok) in [
        (9, 9, 0, true),
        (2, 9, 7, true),
        (0, 9, 9, true),
        (0, 9, u32::MAX, true),
        (most, most, 0, true),
        (10, 9, 0, false),
        (2, 9, 8, false),
        (1, 9, u32::MAX, false),
        (most + 1, most + 1, 0, false),
    ] {
        assert_eq!(
            check_fingerprint_bytes(&answer(bytes, size), offset).is_ok(),
            ok,
            "{bytes} of {size} from {offset}"
        );
    }
}

/// An ask of patron 7 about `count` books.
fn matched(count: u32, with_offers: bool) -> MatchQuery {
    let book = MatchBook {
        title: "Tide".into(),
        ..MatchBook::default()
    };
    MatchQuery {
        patron_id: "7".into(),
        books: vec![book; usize::try_from(count).expect("small")],
        with_offers,
        radar_limit: None,
    }
}

#[test]
fn a_match_asks_about_a_few_named_books_of_one_patron() {
    for (count, with_offers, ok) in [
        (0, false, false),
        (1, false, true),
        (MAX_MATCH_BOOKS, false, true),
        (MAX_MATCH_BOOKS + 1, false, false),
        (MAX_OFFER_BOOKS, true, true),
        (MAX_OFFER_BOOKS + 1, true, false),
    ] {
        let checked = check_match_query(&matched(count, with_offers));
        assert_eq!(checked.is_ok(), ok, "{count} {with_offers}");
    }
    assert_eq!(check_match_query(&matched(1, false)), Ok(7));
    let mut nobody = matched(1, false);
    nobody.patron_id = "0".into();
    let change = |change: fn(&mut MatchBook)| {
        let mut ask = matched(1, false);
        change(&mut ask.books[0]);
        ask
    };
    for ask in [
        nobody,
        change(|book| book.title = " ".into()),
        change(|book| book.asin = Some("B0 1".into())),
        change(|book| book.isbn = Some("\n".into())),
        change(|book| book.description = Some("x".repeat(length(MAX_MATCH_TEXT_BYTES)))),
    ] {
        assert_eq!(
            code(check_match_query(&ask)),
            PluginErrorCode::InvalidParams,
            "{ask:?}"
        );
    }
    let mut most = matched(1, false);
    let text = length(MAX_MATCH_TEXT_BYTES) - "Tide".len();
    most.books[0].description = Some("x".repeat(text));
    assert_eq!(check_match_query(&most), Ok(7));
}

#[test]
fn selected_editions_have_bounded_offers_and_explicit_credit_eligibility() {
    let mut ask = matched(1, true);
    ask.books[0].format = Some("foreign".into());
    assert!(check_match_query(&ask).is_err());
    ask.books[0].format = Some("audio".into());
    assert!(check_match_query(&ask).is_ok());
    let offer = BookOffer {
        audience: Some("member".into()),
        credits: Some(1),
        ..Default::default()
    };
    let mut answer = BookMatches {
        books: vec![BookMatch {
            offers: vec![offer; 6],
            ..Default::default()
        }],
    };
    assert!(check_book_matches(&answer, &ask).is_ok());
    assert!(check_book_matches(&answer, &matched(1, true)).is_err());
    answer.books[0].offers[0].audience = Some("public".into());
    assert!(check_book_matches(&answer, &ask).is_err());
    answer.books[0].offers[0].credits = None;
    answer.books[0].offers.push(BookOffer::default());
    assert!(check_book_matches(&answer, &ask).is_err());
}

#[test]
fn a_taste_radar_is_opt_in_for_one_book() {
    for (count, limit, ok) in [
        (1, 0, false),
        (1, 1, true),
        (1, 6, true),
        (1, 7, false),
        (2, 1, false),
    ] {
        let mut ask = matched(count, false);
        ask.radar_limit = Some(limit);
        assert_eq!(check_match_query(&ask).is_ok(), ok);
    }
}

#[test]
fn a_radar_requires_a_score_and_only_the_requested_axes() {
    let mut ask = matched(1, true);
    let axis = crate::BookRadarAxis {
        name: "é".repeat(32),
        share: 0,
        book_share: 1000,
    };
    let mut answer = BookMatches {
        books: vec![BookMatch {
            radar: vec![axis.clone()],
            ..BookMatch::default()
        }],
    };
    ask.radar_limit = Some(1);
    assert!(check_book_matches(&answer, &ask).is_err());
    answer.books[0].known = true;
    assert!(check_book_matches(&answer, &matched(1, true)).is_err());
    assert!(check_book_matches(&answer, &ask).is_ok());
    answer.books[0].radar.push(axis.clone());
    assert!(check_book_matches(&answer, &ask).is_err());
    ask.radar_limit = Some(2);
    assert!(check_book_matches(&answer, &ask).is_ok());
    for invalid in [String::new(), "  ".into(), "a\nb".into(), "é".repeat(33)] {
        answer.books[0].radar[0].name = invalid;
        assert!(check_book_matches(&answer, &ask).is_err());
    }
    answer.books[0].radar[0] = axis;
    answer.books[0].radar[0].book_share = 1001;
    assert!(check_book_matches(&answer, &ask).is_err());
    answer.books[0].radar[0].book_share = 0;
    answer.books[0].radar[0].share = 1001;
    assert!(check_book_matches(&answer, &ask).is_err());
}

#[test]
fn a_discover_page_is_only_for_an_unheld_book_when_asking_for_offers() {
    let mut answer = BookMatches {
        books: vec![BookMatch {
            discover_url: Some("https://books.example.org/books/shop/1234".into()),
            ..BookMatch::default()
        }],
    };
    let offers = matched(1, true);
    assert!(check_book_matches(&answer, &offers).is_ok());
    assert!(check_book_matches(&answer, &matched(1, false)).is_err());
    answer.books[0].held = true;
    assert!(check_book_matches(&answer, &offers).is_err());
    answer.books[0].discover_url = None;
    answer.books[0].library_url = Some("https://books.example.org/books/held".into());
    assert!(check_book_matches(&answer, &offers).is_ok());
    answer.books[0].held = false;
    assert!(check_book_matches(&answer, &offers).is_err());
}

#[test]
fn a_match_answers_each_book_and_no_more_than_was_asked() {
    let answer = |change: fn(&mut BookMatch)| {
        let mut book = BookMatch {
            known: true,
            percent: 100,
            ..BookMatch::default()
        };
        change(&mut book);
        BookMatches { books: vec![book] }
    };
    let offer = |book: &mut BookMatch| book.offers.push(BookOffer::default());
    let sample = |book: &mut BookMatch| book.sample_url = Some("https://a.example/b".into());
    for (answer, with_offers, ok) in [
        (answer(|_| ()), false, true),
        (answer(offer), true, true),
        (answer(sample), true, true),
        (answer(offer), false, false),
        (answer(sample), false, false),
        (answer(|book| book.percent = 101), false, false),
        (answer(|book| book.known = false), false, false),
        (BookMatches::default(), false, false),
    ] {
        let checked = check_book_matches(&answer, &matched(1, with_offers));
        assert_eq!(checked.is_ok(), ok, "{answer:?} {with_offers}");
    }
}

#[test]
fn every_area_names_its_scope() {
    let scopes: Vec<String> = LibraryArea::LIBRARY
        .into_iter()
        .chain(LibraryArea::DISCOVER)
        .map(LibraryArea::read_scope)
        .collect();
    assert_eq!(
        scopes,
        [
            "library.books:read",
            "library.downloads:read",
            "library.holdings:read",
            "library.fingerprints:read",
            "library.listings:read",
            "discover.search:read",
            "discover.shelves:read",
            "discover.matches:read",
        ]
    );
}
