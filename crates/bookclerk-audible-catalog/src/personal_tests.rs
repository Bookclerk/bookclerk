#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;

#[test]
fn audible_times_read_in_every_shape_it_writes() {
    let want = 1_765_879_798_000;
    assert_eq!(parse_audible_time("2025-12-16T10:09:58Z"), Some(want));
    assert_eq!(
        parse_audible_time("2025-12-16T10:09:58.000+00:00"),
        Some(want)
    );
    assert_eq!(
        parse_audible_time("2025-12-16T05:09:58.000-0500"),
        Some(want)
    );
    assert_eq!(parse_audible_time("2025-12-16T10:09:58"), Some(want));
    // `annotations/lastpositions` puts a space between date and time.
    assert_eq!(parse_audible_time("2025-12-16 10:09:58"), Some(want));
    assert_eq!(
        parse_audible_time("2025-12-16 10:09:58.250"),
        Some(want + 250)
    );
    assert_eq!(parse_audible_time("yesterday"), None);
    assert_eq!(parse_audible_time("1969-12-31T23:59:59Z"), None);
}

#[test]
fn positions_keep_existing_entries_and_only_bounded_values() {
    let body = br#"{"asin_last_position_heard_annots":[
        {"asin":"b0book0001","last_position_heard":{"position_ms":61000,"status":"Exists","last_updated":"2025-12-16T10:09:58Z"}},
        {"asin":"B0BOOK0002","last_position_heard":{"status":"DoesNotExist"}},
        {"asin":"B0BOOK0003","last_position_heard":{"position_ms":-4,"status":"Exists"}},
        {"asin":"B0BOOK0004","last_position_heard":{"position_ms":3600000000001,"status":"Exists"}},
        {"asin":"short","last_position_heard":{"position_ms":5,"status":"Exists"}},
        {"asin":"B0BOOK0001","last_position_heard":{"position_ms":7,"status":"EXISTS"}},
        {"asin":"B0BOOK0005","last_position_heard":{"position_ms":0,"status":"exists","last_updated":"soon"}}
    ]}"#;
    assert_eq!(
        parse_last_positions(body).unwrap(),
        vec![
            PositionRead {
                asin: "B0BOOK0001".into(),
                position_ms: Some(61_000),
                changed_at_ms: 1_765_879_798_000,
            },
            PositionRead {
                asin: "B0BOOK0003".into(),
                position_ms: None,
                changed_at_ms: 0,
            },
            PositionRead {
                asin: "B0BOOK0004".into(),
                position_ms: None,
                changed_at_ms: 0,
            },
            PositionRead {
                asin: "B0BOOK0005".into(),
                position_ms: Some(0),
                changed_at_ms: 0,
            },
        ]
    );
    assert_eq!(parse_last_positions(b"{}").unwrap(), vec![]);
    assert_eq!(
        parse_last_positions(b"[]"),
        Err(PersonalReplyError::MissingList(
            "asin_last_position_heard_annots"
        ))
    );
    assert_eq!(
        parse_last_positions(b"<html>"),
        Err(PersonalReplyError::NotJson)
    );
}

#[test]
fn finished_marks_keep_the_latest_per_title_and_a_sane_token() {
    let body = br#"{"continuation_token":"abc123","mark_as_finished_status_list":[
        {"asin":"B0BOOK0001","is_marked_as_finished":true,"event_timestamp":"2025-12-16T10:00:00Z"},
        {"asin":"B0BOOK0001","is_marked_as_finished":false,"event_timestamp":"2025-12-15T10:00:00Z"},
        {"asin":"B0BOOK0002","is_marked_as_finished":false,"update_date":"2025-12-16T10:00:00Z"},
        {"asin":"B0BOOK0003","is_marked_as_finished":"yes"}
    ]}"#;
    let page = parse_finished_page(body).unwrap();
    assert_eq!(page.continuation.as_deref(), Some("abc123"));
    assert_eq!(
        page.marks,
        vec![
            FinishedRead {
                asin: "B0BOOK0001".into(),
                finished: true,
                changed_at_ms: 1_765_879_200_000,
            },
            FinishedRead {
                asin: "B0BOOK0002".into(),
                finished: false,
                changed_at_ms: 1_765_879_200_000,
            },
        ]
    );
    let spaced = br#"{"continuation_token":"a b","mark_as_finished_status_list":[]}"#;
    let spaced = parse_finished_page(spaced).unwrap();
    assert_eq!(spaced.continuation, None);
    assert!(spaced.unusable_continuation, "a bad token is not the end");
    for last in [
        &br#"{"mark_as_finished_status_list":[]}"#[..],
        br#"{"continuation_token":null,"mark_as_finished_status_list":[]}"#,
        br#"{"continuation_token":"","mark_as_finished_status_list":[]}"#,
    ] {
        let page = parse_finished_page(last).unwrap();
        assert_eq!(page.continuation, None);
        assert!(
            !page.unusable_continuation,
            "{}",
            String::from_utf8_lossy(last)
        );
    }
    let numeric = br#"{"continuation_token":7,"mark_as_finished_status_list":[]}"#;
    assert!(parse_finished_page(numeric).unwrap().unusable_continuation);
}

#[test]
fn a_review_reads_whole_stars_and_clean_text() {
    let body = br#"{"review_list":[{
        "id":"R1","title":"Loved\nit &amp; more","body":"Line one\u0007\nline &lt;two&gt;",
        "ratings":{"overall_rating":5,"performance_rating":0,"story_rating":4.5},
        "submission_date":"2025-12-16T10:09:58Z"
    },{"title":"someone else"}]}"#;
    assert_eq!(
        parse_user_review(body).unwrap(),
        Some(ReviewRead {
            overall: Some(5),
            performance: None,
            story: None,
            title: Some("Loved it & more".into()),
            text: Some("Line one\nline <two>".into()),
            changed_at_ms: 1_765_879_798_000,
        })
    );
    assert_eq!(parse_user_review(br#"{"review_list":[]}"#).unwrap(), None);
    assert_eq!(
        parse_user_review(br#"{"review_list":[{"ratings":{}}]}"#).unwrap(),
        None
    );
}

#[test]
fn long_review_text_is_cut_on_a_character_boundary() {
    let long = "é".repeat(MAX_REVIEW_TEXT_BYTES);
    let body =
        serde_json::to_vec(&json!({ "review_list": [{ "body": long, "title": "t".repeat(400) }] }))
            .unwrap();
    let review = parse_user_review(&body).unwrap().unwrap();
    assert!(review.text.unwrap().len() <= MAX_REVIEW_TEXT_BYTES);
    assert_eq!(review.title.unwrap().len(), MAX_REVIEW_TITLE_BYTES);
}

#[test]
fn a_review_write_sends_set_ratings_and_non_empty_text() {
    let body = review_request_body(&ReviewWrite {
        asin: "B0BOOK0001".into(),
        overall: Some(4),
        performance: Some(0),
        story: Some(6),
        title: Some("  ".into()),
        text: Some("Great".into()),
    });
    assert_eq!(
        body,
        json!({"review": {
            "asin": "B0BOOK0001",
            "rating_dimensions": [{"dimension": "overall", "rating": 4}],
            "text": "Great",
        }})
    );
    assert!(review_saved(br#"{"review_id":"R123"}"#));
    assert!(review_saved(br#"{"review_id":42}"#));
    assert!(!review_saved(br#"{"message":"nope"}"#));
    assert!(!review_saved(b"not json"));
}

#[test]
fn finished_events_name_the_manual_mark_and_its_time() {
    let body = finished_events_body(&[
        FinishedWrite {
            asin: "B0BOOK0001".into(),
            finished: true,
            at_ms: 1_765_879_798_000,
            runtime_ms: Some(3_600_000),
        },
        FinishedWrite {
            asin: "B0BOOK0002".into(),
            finished: false,
            at_ms: 0,
            runtime_ms: None,
        },
    ]);
    assert_eq!(
        body,
        json!({"stats": [
            {
                "asin": "B0BOOK0001", "asin_owned": true,
                "event_type": "ManualMarkAsFinished",
                "event_timestamp": "2025-12-16T10:09:58.000+0000",
                "local_timezone": "UTC", "store": "Audible", "length_of_book": 3_600_000,
            },
            {
                "asin": "B0BOOK0002", "asin_owned": true,
                "event_type": "ManualMarkAsUnfinished",
                "event_timestamp": "1970-01-01T00:00:00.000+0000",
                "local_timezone": "UTC", "store": "Audible",
            },
        ]})
    );
    assert_eq!(finished_start_date(0), "1970-01-01T00:00:00.000Z");
}

#[test]
fn a_guided_review_reads_as_questions_and_answers() {
    let guided = json!([
        {"type": "text", "question": "Why?", "id": "q1", "answer": "Because &amp; so"},
        {"type": "text", "question": "Skipped", "id": "q2", "answer": ""},
        {"type": "text", "id": "q3", "answer": "Bare answer"}
    ])
    .to_string();
    let body = serde_json::to_vec(&json!({ "review_list": [{ "body": guided }] })).unwrap();
    let review = parse_user_review(&body).unwrap().unwrap();
    assert_eq!(
        review.text.as_deref(),
        Some("Why?\nBecause & so\n\nBare answer")
    );
    // A body that only looks like JSON stays as written.
    let body = br#"{"review_list":[{"body":"[1, 2] is a list"}]}"#;
    assert_eq!(
        parse_user_review(body).unwrap().unwrap().text.as_deref(),
        Some("[1, 2] is a list")
    );
    // So does an array that is not shaped like Audible's guided review.
    let body = br#"{"review_list":[{"body":"[{\"answer\":\"literal example\"}]"}]}"#;
    assert_eq!(
        parse_user_review(body).unwrap().unwrap().text.as_deref(),
        Some(r#"[{"answer":"literal example"}]"#)
    );
}

#[test]
fn the_content_acr_is_read_and_a_position_names_it() {
    let read = |body: &str| parse_content_acr(body.as_bytes());
    assert_eq!(
        read(
            r#"{"content_metadata":{"content_reference":{"acr":" CR!ABC ","version":"42"},"last_position_heard":{"position_ms":1}}}"#
        ),
        Ok(Some("CR!ABC".into()))
    );
    assert_eq!(read(r#"{"content_metadata":{}}"#), Ok(None));
    assert_eq!(
        read(r#"{"content_metadata":{"content_reference":{"acr":"a b"}}}"#),
        Ok(None)
    );
    let long = "A".repeat(MAX_ACR_BYTES + 1);
    assert_eq!(
        read(&format!(
            r#"{{"content_metadata":{{"content_reference":{{"acr":"{long}"}}}}}}"#
        )),
        Ok(None)
    );
    assert_eq!(read("<html>"), Err(PersonalReplyError::NotJson));
    assert_eq!(
        read(r#"{"content_metadata":[]}"#),
        Err(PersonalReplyError::MissingObject("content_metadata"))
    );
    assert_eq!(
        position_request_body("B0BOOK0001", "CR!ABC", 60_000),
        serde_json::json!({"acr": "CR!ABC", "asin": "B0BOOK0001", "position_ms": 60_000})
    );
}

/// The live `lastpositions` reply dates a position with a space between
/// date and time; a zero there is a restart, so it keeps its change time.
#[test]
fn a_live_last_position_keeps_its_change_time() {
    let body = br#"{"asin_last_position_heard_annots":[{"asin":"1549142194","last_position_heard":{"last_updated":"2022-07-27 21:30:22.71","position_ms":0,"status":"Exists"}}],"response_groups":["always-returned"]}"#;
    let read = parse_last_positions(body).expect("the reply reads");
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].position_ms, Some(0));
    assert_eq!(read[0].changed_at_ms, 1_658_957_422_710);
}

#[test]
fn a_wishlist_page_lists_each_asin_once_with_when_it_was_added() {
    let body = br#"{"continuation_token":"NEXT","items":[
        {"asin":"B0WANT0001","addition_date":"2025-12-16T10:09:58Z"},
        {"asin":" b0want0002 ","addition_date":null},
        {"asin":"B0WANT0001","addition_date":"2026-07-01T00:00:00Z"},
        {"title":"no asin"}]}"#;
    let page = parse_wishlist_page(body).unwrap();
    let listed: Vec<(&str, u64)> = page
        .items
        .iter()
        .map(|item| (item.asin.as_str(), item.added_at_ms))
        .collect();
    assert_eq!(
        listed,
        [("B0WANT0001", 1_765_879_798_000), ("B0WANT0002", 0)]
    );
    assert_eq!(page.continuation.as_deref(), Some("NEXT"));
    assert!(!page.unusable_continuation);
    let page = parse_wishlist_page(br#"{"items":[],"continuation_token":"a b"}"#).unwrap();
    assert_eq!(page.continuation, None);
    assert!(page.unusable_continuation, "more titles follow");
    assert_eq!(
        parse_wishlist_page(br#"{"items":7}"#),
        Err(PersonalReplyError::MissingList("items"))
    );
}

#[test]
fn a_wishlist_change_names_the_lists_state() {
    let state = parse_collection_state(br#"{"state_token":"1750324850749"}"#).unwrap();
    assert_eq!(state.as_deref(), Some("1750324850749"));
    assert_eq!(parse_collection_state(b"{}"), Ok(None));
    assert_eq!(
        parse_collection_state(br#"{"state_token":"a b"}"#),
        Ok(None)
    );
    assert_eq!(
        parse_collection_state(b"<html>"),
        Err(PersonalReplyError::NotJson)
    );
    assert_eq!(
        wishlist_add_body(&["B0WANT0001".to_owned()], "7"),
        serde_json::json!({
            "collection_id": "__WISHLIST", "asins": ["B0WANT0001"], "state_token": "7"
        })
    );
}

/// A cursor names the place it was made for, and only cursors made here are
/// taken.
#[test]
fn a_wishlist_cursor_reads_back_and_a_foreign_one_is_refused() {
    assert_eq!(WishlistPlace::parse(""), Some(WishlistPlace::default()));
    for (cursor, skip, token) in [("50.", 50, None), ("0.P.2", 0, Some("P.2"))] {
        let place = WishlistPlace {
            token: token.map(str::to_owned),
            skip,
        };
        assert_eq!(place.cursor(), cursor);
        assert_eq!(WishlistPlace::parse(cursor), Some(place));
    }
    for cursor in ["x", "0.", "-1.T", "1", "3.a b", "+5.T", "05.T"] {
        assert_eq!(WishlistPlace::parse(cursor), None, "{cursor}");
    }
}
