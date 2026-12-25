//! What the `LIBRARY` and `DISCOVER` checks let through.

use super::*;
use crate::generated::{BookRef, DownloadEntry, HoldingEntry};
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
            "discover.search:read",
            "discover.shelves:read",
        ]
    );
}
