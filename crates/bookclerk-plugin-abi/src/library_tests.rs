//! What the `LIBRARY` and `DISCOVER` checks let through.

use super::*;
use crate::generated::{
    AudioFingerprint, BookRef, DownloadEntry, EditionListing, FingerprintedCopy, HoldingEntry,
    RecordingVector,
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
fn a_recordings_vector_names_its_files_and_is_numbers() {
    let page = |change: fn(&mut RecordingVector)| {
        let mut entry = RecordingVector {
            edition_id: "e1".into(),
            files: vec!["0".repeat(64)],
            model: "@embedder/tiny".into(),
            vector: [0.6_f32, 0.8]
                .iter()
                .flat_map(|n| n.to_le_bytes())
                .collect(),
            ..RecordingVector::default()
        };
        change(&mut entry);
        VectorPage {
            vectors: vec![entry],
            cursor: None,
        }
    };
    check_vector_page(&page(|_| {}), 1).expect("well formed");
    assert!(check_vector_page(&page(|_| {}), 0).is_err());
    let changes: [fn(&mut RecordingVector); 8] = [
        |entry| entry.edition_id.clear(),
        |entry| entry.model.clear(),
        |entry| entry.files.clear(),
        |entry| entry.files = vec!["0".repeat(64); length(MAX_FINGERPRINT_FILES) + 1],
        |entry| entry.files.push("tide".into()),
        |entry| entry.vector.clear(),
        |entry| entry.vector.push(0),
        |entry| entry.vector.extend(f32::NAN.to_le_bytes()),
    ];
    for (at, change) in changes.into_iter().enumerate() {
        assert_eq!(
            code(check_vector_page(&page(change), 1)),
            PluginErrorCode::Internal,
            "change {at}"
        );
    }
    let ask = |limit| VectorQuery {
        cursor: None,
        limit: Some(limit),
    };
    let most = check_vector_query(&ask(0)).expect("the most").limit;
    assert_eq!(most, MAX_VECTOR_PAGE);
    assert_eq!(
        code(check_vector_query(&ask(most + 1)).map(drop)),
        PluginErrorCode::InvalidParams
    );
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
            "library.vectors:read",
            "discover.search:read",
            "discover.shelves:read",
        ]
    );
}
