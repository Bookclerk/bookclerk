//! What each event counts as.

use chrono::Utc;

use super::*;

/// An outbox record with `event_type` and `payload`.
fn event(event_type: &str, payload: &str) -> DomainEventRecord {
    serde_json::from_value(serde_json::json!({
        "id": "e",
        "event_type": event_type,
        "schema_version": 1,
        "occurred_at": Utc::now(),
        "account_id": "",
        "correlation_id": "",
        "causation_id": "",
        "dedup_key": "",
        "payload": payload,
        "ordering_key": "",
        "dispatch_state": "pending",
        "created_at": Utc::now(),
    }))
    .expect("record")
}

#[test]
fn a_patrons_own_change_counts_and_others_do_not() {
    let by = |origin: &str| {
        format!(r#"{{"userId":7,"workId":"wk_1","editionId":null,"origin":"{origin}"}}"#)
    };
    for (kind, counted) in [
        (WISHLIST_ADDED, ConversionKind::Wishlist),
        (PROGRESS_STARTED, ConversionKind::Started),
        (PROGRESS_FINISHED, ConversionKind::Finished),
    ] {
        for origin in ["patron", "plugin"] {
            assert_eq!(
                parse(&event(kind, &by(origin))),
                Ok(Some(Happened {
                    kind: counted,
                    user_id: Some(7),
                    work_id: Some("wk_1".into()),
                    edition_id: None,
                })),
                "{kind} {origin}"
            );
        }
        for origin in ["store", "library", "import", "host"] {
            assert_eq!(
                parse(&event(kind, &by(origin))),
                Ok(None),
                "{kind} {origin}"
            );
        }
        assert_eq!(
            parse(&event(kind, r#"{"workId":"wk_1","origin":"patron"}"#)),
            Ok(None),
            "{kind} without a user"
        );
    }
}

#[test]
fn an_acquisition_is_the_whole_librarys() {
    assert_eq!(
        parse(&event(BOOK_ACQUIRED, r#"{"editionId":"ed_1","userId":7}"#)),
        Ok(Some(Happened {
            kind: ConversionKind::Acquisition,
            user_id: None,
            work_id: None,
            edition_id: Some("ed_1".into()),
        }))
    );
}

#[test]
fn a_foreign_event_is_refused() {
    assert!(parse(&event("rating_saved", "{}")).is_err());
    assert!(parse(&event(BOOK_ACQUIRED, "1")).is_err());
    assert!(is_engagement_consumer_id(ENGAGEMENT_CONSUMER_ID));
    assert!(!is_engagement_consumer_id("host:discover"));
    assert!(ENGAGEMENT_CONSUMER_ID.starts_with(bookclerk_library::HOST_CONSUMER_PREFIX));
    assert_eq!(catalog_subscriptions().len(), CONVERSION_EVENT_TYPES.len());
}
