//! Tests of the `ACTIVITY` and `PATRONS` checks.

use super::*;
use crate::generated::{
    ActivityFollowKind, ActivityRemove, FinishedSet, PatronEntry, PositionSet, ProgressEntry,
    RatingSet, ReadingStatusSet, ReviewEntry, ReviewSet, WishAdd,
};
use crate::PluginErrorCode;

fn work(id: &str) -> BookRef {
    BookRef {
        work_id: Some(id.into()),
        ..BookRef::default()
    }
}

fn edit(change: ActivityChange) -> ActivityEdit {
    ActivityEdit {
        patron_id: "42".into(),
        change,
    }
}

fn code<T: std::fmt::Debug>(result: Result<T>) -> PluginErrorCode {
    result.expect_err("refused").code
}

#[test]
fn a_patron_id_has_one_spelling() {
    assert_eq!(parse_patron_id("42"), Some(42));
    assert_eq!(parse_patron_id("9223372036854775807"), Some(i64::MAX));
    for bad in [
        "",
        "0",
        "042",
        "-1",
        "+1",
        " 1",
        "1 ",
        "9223372036854775808",
        "٣",
        "a",
    ] {
        assert_eq!(parse_patron_id(bad), None, "{bad:?}");
    }
}

#[test]
fn a_book_has_exactly_one_name() {
    assert_eq!(check_book(&work("w1")).unwrap(), BookName::Work("w1"));
    let mut book = BookRef {
        product_id: Some("p".into()),
        plugin_key: Some("platform:bookclerk/source-chirp".into()),
        ..BookRef::default()
    };
    assert_eq!(
        check_book(&book).unwrap(),
        BookName::Product {
            plugin_key: Some("platform:bookclerk/source-chirp"),
            product_id: "p"
        }
    );
    book.isbn = Some("9780000000000".into());
    assert!(check_book(&book).is_err(), "two names");
    assert!(check_book(&BookRef::default()).is_err(), "no name");
    // An empty text is an absent one.
    assert!(check_book(&work("")).is_err());
    let mut keyed = work("w1");
    keyed.plugin_key = Some("k".into());
    assert!(check_book(&keyed).is_err(), "a key without its product id");
    for bad in ["a b", "a\n", "é", &"x".repeat(257)] {
        assert!(check_book(&work(bad)).is_err(), "{bad:?}");
    }
}

#[test]
fn changes_are_checked() {
    let book = work("w1");
    let rating = |overall, story| {
        edit(ActivityChange::SetRating(RatingSet {
            book: work("w1"),
            overall,
            story,
            ..RatingSet::default()
        }))
    };
    let review = |title: &str, text: &str| {
        edit(ActivityChange::SetReview(ReviewSet {
            book: work("w1"),
            title: Some(title.into()),
            text: text.into(),
            changed_at_unix_ms: None,
        }))
    };
    let status = |status, day: &str| {
        edit(ActivityChange::SetReadingStatus(ReadingStatusSet {
            book: work("w1"),
            status,
            started_on: Some(day.into()),
            ..ReadingStatusSet::default()
        }))
    };
    let wish = |title: &str| {
        edit(ActivityChange::AddWish(WishAdd {
            book: work("w1"),
            title: Some(title.into()),
            authors: None,
        }))
    };
    let follow = |id: &str| {
        edit(ActivityChange::AddFollow(ActivityFollowRef {
            kind: ActivityFollowKind::Series,
            id: id.into(),
        }))
    };
    let position = |position_ms| {
        edit(ActivityChange::SetPosition(PositionSet {
            book: work("w1"),
            position_ms,
            changed_at_unix_ms: None,
        }))
    };
    for good in [
        wish("Dune"),
        wish(""),
        edit(ActivityChange::RemoveWish(book.clone())),
        follow("s1"),
        position(5),
        edit(ActivityChange::SetFinished(FinishedSet {
            book: book.clone(),
            finished: true,
            changed_at_unix_ms: Some(1),
        })),
        status(ReadingStatus::Read, "2026-02-03"),
        status(ReadingStatus::None, ""),
        rating(Some(4.5), None),
        rating(Some(0.0), Some(0.5)),
        review("Good", "Loved it"),
        edit(ActivityChange::RemoveRating(ActivityRemove {
            book: book.clone(),
            changed_at_unix_ms: None,
        })),
    ] {
        assert_eq!(check_activity_edit(&good).unwrap(), 42, "{good:?}");
    }
    for bad in [
        wish("a\u{7}b"),
        wish(&"x".repeat(1025)),
        follow(""),
        position(u64::MAX),
        status(ReadingStatus::Unknown, ""),
        status(ReadingStatus::Read, "2026-02-31"),
        rating(None, None),
        rating(Some(5.5), None),
        rating(Some(4.25), None),
        rating(Some(f64::NAN), None),
        review("Good", " "),
        review(&"t".repeat(MAX_REVIEW_TITLE_BYTES + 1), "x"),
        review("", &"t".repeat(MAX_REVIEW_TEXT_BYTES + 1)),
        ActivityEdit {
            patron_id: "0".into(),
            ..position(1)
        },
    ] {
        assert_eq!(
            code(check_activity_edit(&bad)),
            PluginErrorCode::InvalidParams
        );
    }
}

#[test]
fn every_change_and_kind_has_one_area() {
    let book = work("w");
    assert_eq!(
        ActivityArea::of_change(&ActivityChange::RemoveWish(book)).write_scope(),
        "activity.wishlist:write"
    );
    assert_eq!(
        ActivityArea::of_kind(ActivityKind::ReadingStatus).read_scope(),
        "activity.progress:read"
    );
    assert_eq!(
        ActivityArea::Reviews.identity_scope(),
        "activity.reviews.identity:read"
    );
}

#[test]
fn queries_are_checked() {
    let query = |kind| ActivityQuery {
        kind,
        ..ActivityQuery::default()
    };
    let plain = query(ActivityKind::Wish);
    let checked = check_activity_query(&plain).unwrap();
    assert_eq!(checked.limit, MAX_ACTIVITY_PAGE);
    assert_eq!(
        (checked.patron, checked.work_id, checked.cursor),
        (None, None, None)
    );
    let of_patron = ActivityQuery {
        patron_id: Some("7".into()),
        work_id: Some("w".into()),
        limit: Some(3),
        ..query(ActivityKind::Rating)
    };
    let checked = check_activity_query(&of_patron).unwrap();
    assert_eq!(
        (checked.patron, checked.work_id, checked.limit),
        (Some(7), Some("w"), 3)
    );

    let refuse = |query: ActivityQuery| code(check_activity_query(&query));
    assert_eq!(
        refuse(ActivityQuery {
            patron_id: Some("x".into()),
            ..query(ActivityKind::Wish)
        }),
        PluginErrorCode::InvalidParams
    );
    assert_eq!(
        refuse(ActivityQuery {
            work_id: Some("w".into()),
            ..query(ActivityKind::Follow)
        }),
        PluginErrorCode::InvalidParams
    );
    assert_eq!(
        refuse(ActivityQuery {
            work_id: Some("w w".into()),
            ..query(ActivityKind::Wish)
        }),
        PluginErrorCode::InvalidParams
    );
    assert_eq!(
        refuse(ActivityQuery {
            limit: Some(MAX_ACTIVITY_PAGE + 1),
            ..query(ActivityKind::Wish)
        }),
        PluginErrorCode::InvalidParams
    );
    assert_eq!(
        refuse(ActivityQuery {
            cursor: Some("\u{1}".into()),
            ..query(ActivityKind::Wish)
        }),
        PluginErrorCode::InvalidCursor
    );
}

#[test]
fn a_page_names_nobody_without_the_identity_scope() {
    let query = ActivityQuery {
        kind: ActivityKind::Review,
        limit: Some(1),
        ..ActivityQuery::default()
    };
    let checked = check_activity_query(&query).unwrap();
    let review = |patron: Option<&str>| {
        ActivityEntry::Review(ReviewEntry {
            patron_id: patron.map(str::to_string),
            work_id: "w".into(),
            changed_at_unix_ms: 1,
        })
    };
    let page = |entries| ActivityPage {
        entries,
        cursor: None,
    };
    check_activity_page(&page(vec![review(None)]), &checked, false).unwrap();
    check_activity_page(&page(vec![review(Some("1"))]), &checked, true).unwrap();
    for bad in [
        page(vec![review(Some("1"))]),
        page(vec![review(None), review(None)]),
        page(vec![ActivityEntry::Progress(ProgressEntry::default())]),
    ] {
        assert_eq!(
            code(check_activity_page(&bad, &checked, false)),
            PluginErrorCode::Internal
        );
    }
}

#[test]
fn patron_calls_are_checked() {
    let list = |cursor: &str, limit| PatronListParams {
        cursor: Some(cursor.into()),
        limit: Some(limit),
    };
    assert_eq!(check_patron_list(&list("", 0)).unwrap(), (None, 200));
    assert_eq!(check_patron_list(&list("12", 5)).unwrap(), (Some(12), 5));
    assert_eq!(
        code(check_patron_list(&list("x", 5))),
        PluginErrorCode::InvalidCursor
    );
    assert!(check_patron_list(&list("", 201)).is_err());
    let page = PatronPage {
        patrons: vec![PatronEntry::default(); 2],
        cursor: None,
    };
    check_patron_page(&page, 2).unwrap();
    assert_eq!(code(check_patron_page(&page, 1)), PluginErrorCode::Internal);

    let link = |external_id: &str, label: &str| PatronLinkParams {
        external_id: external_id.into(),
        label: label.into(),
    };
    check_patron_link(&link("1234567890", "robin 🦉 on Discord")).unwrap();
    for bad in [
        link("", "robin"),
        link("a\n", "robin"),
        link(&"1".repeat(257), "robin"),
        link("1", "  "),
        link("1", &"r".repeat(129)),
        link("1", "robin\u{202e}nimda"),
        link("1", "ro\u{200b}bin"),
        link("1", "ro\u{61c}bin"),
        link("1", "ro\u{ad}bin"),
        link("1", "\u{3164}"),
    ] {
        assert_eq!(
            code(check_patron_link(&bad)),
            PluginErrorCode::InvalidParams
        );
    }
}

#[test]
fn a_typed_code_reads_the_way_people_type_it() {
    for typed in ["ABCD-2345", "abcd 2345", " aBcD23-45 ", "A B C D-2 3 4 5"] {
        assert_eq!(normalize_link_code(typed).as_deref(), Some("ABCD2345"));
    }
    assert_eq!(
        normalize_link_code("oil0-0000").as_deref(),
        Some("01100000")
    );
    for bad in [
        "",
        "ABCD-234",
        "ABCD-23456",
        "ABCU-2345",
        "ABCD_2345",
        "ÀBCD2345",
    ] {
        assert_eq!(normalize_link_code(bad), None, "{bad:?}");
    }
    assert_eq!(
        normalize_link_code(&format!("ABCD2345{}", " ".repeat(64))),
        None
    );
}

#[test]
fn a_redeem_names_one_code_and_an_account_only_for_a_patron() {
    let patron = RedeemCodeParams {
        code: Some("abcd-2345".into()),
        external_id: Some("42".into()),
        label: Some("@riley".into()),
        ..RedeemCodeParams::default()
    };
    let checked = check_redeem_code(&patron).unwrap();
    assert_eq!(checked.code, LinkCodeRef::Code("ABCD2345".into()));
    assert_eq!(checked.account.unwrap().external_id, "42");
    let library = RedeemCodeParams {
        kind: LinkCodeKind::Library,
        code_hash: Some("h".repeat(43)),
        ..RedeemCodeParams::default()
    };
    assert_eq!(check_redeem_code(&library).unwrap().account, None);
    let mistyped = RedeemCodeParams {
        code: Some("abcd".into()),
        ..patron.clone()
    };
    assert_eq!(
        code(check_redeem_code(&mistyped)),
        PluginErrorCode::NotFound
    );
    for bad in [
        RedeemCodeParams {
            code: None,
            ..patron.clone()
        },
        RedeemCodeParams {
            code_hash: library.code_hash.clone(),
            ..patron.clone()
        },
        RedeemCodeParams {
            label: None,
            ..patron.clone()
        },
        RedeemCodeParams {
            external_id: Some(String::new()),
            ..patron.clone()
        },
        RedeemCodeParams {
            kind: LinkCodeKind::Library,
            ..patron.clone()
        },
        RedeemCodeParams {
            code_hash: Some("h".repeat(42)),
            ..library.clone()
        },
        RedeemCodeParams {
            code_hash: Some("+".repeat(43)),
            ..library.clone()
        },
    ] {
        assert_eq!(
            code(check_redeem_code(&bad)),
            PluginErrorCode::InvalidParams,
            "{bad:?}"
        );
    }
    // A code never reaches a log through its Debug form.
    assert!(!format!("{:?}", check_redeem_code(&patron)).contains("2345"));
}
