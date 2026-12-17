#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use audible_rs::auth::Authenticator;
use bookclerk_plugin_sdk::AccountCredential;
use serde_json::json;
use wiremock::matchers::{body_json, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

/// A client whose API calls go to `server`.
fn client_for_server(server: &MockServer) -> Client {
    let auth = Authenticator::from_value(json!({
        "country_code": "us",
        "identity": {"customer_id": "amzn1.account.TEST"},
        "bearer": {
            "access_token": "Atna|synthetic",
            "refresh_token": "Atnr|synthetic",
            "expires": 9999999999.0
        }
    }))
    .unwrap();
    let url = url::Url::parse(&server.uri()).unwrap();
    Client::builder(auth)
        .api_base_override(url.clone())
        .auth_base_override(url)
        .build()
        .unwrap()
}

/// Read parameters for `account` asking `fields` of `ids`.
fn read_params(account: &str, ids: &[&str], fields: PersonalFields) -> ReadPersonalStateParams {
    ReadPersonalStateParams {
        account_id: account.into(),
        product_ids: ids.iter().map(|s| (*s).to_owned()).collect(),
        fields,
        ..ReadPersonalStateParams::default()
    }
}

/// Checks that a read merges positions finished marks and reviews per title.
#[tokio::test]
async fn a_read_merges_positions_finished_marks_and_reviews_per_title() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1.0/annotations/lastpositions"))
        .and(query_param("asins", "B0BOOK0001,B0BOOK0002"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "asin_last_position_heard_annots": [
                {"asin": "B0BOOK0001", "last_position_heard": {
                    "position_ms": 61000, "status": "Exists",
                    "last_updated": "2025-12-16T10:09:58Z"}},
                {"asin": "B0BOOK0002", "last_position_heard": {"status": "DoesNotExist"}}
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/1.0/catalog/products"))
        .and(query_param("asins", "B0BOOK0001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "products": [{"asin": "B0BOOK0001", "title": "One", "runtime_length_min": 600}]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/1.0/stats/status/finished"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "mark_as_finished_status_list": [
                {"asin": "B0BOOK0002", "is_marked_as_finished": true,
                 "event_timestamp": "2025-12-15T10:00:00Z"},
                {"asin": "B0BOOK0099", "is_marked_as_finished": true}
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/1.0/library/reviews/B0BOOK0001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "review_list": [{"title": "Good", "body": "Fun",
                "ratings": {"overall_rating": 4, "story_rating": 5},
                "submission_date": "2025-12-14T10:00:00Z"}]
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/1.0/library/reviews/B0BOOK0002"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;

    let client = client_for_server(&server);
    // Lower case and a repeat are folded; a non-ASIN is dropped.
    let params = read_params(
        "acct-merge",
        &["b0book0001", "B0BOOK0002", "B0BOOK0001", "nope"],
        reads(),
    );
    let asins = vec!["B0BOOK0001".to_owned(), "B0BOOK0002".to_owned()];
    let entries = read_entries(&client, "us", &params, &asins).await.unwrap();
    assert_eq!(
        entries,
        vec![
            PersonalStateEntry {
                product_id: "B0BOOK0001".into(),
                position_ms: Some(61_000),
                position_changed_at_unix_ms: Some(1_765_879_798_000),
                runtime_ms: Some(36_000_000),
                rating_overall: Some(4),
                rating_story: Some(5),
                ratings_changed_at_unix_ms: Some(1_765_706_400_000),
                review_title: Some("Good".into()),
                review_text: Some("Fun".into()),
                review_changed_at_unix_ms: Some(1_765_706_400_000),
                ..PersonalStateEntry::default()
            },
            PersonalStateEntry {
                product_id: "B0BOOK0002".into(),
                finished: FinishedState::Finished,
                finished_changed_at_unix_ms: Some(1_765_792_800_000),
                ..PersonalStateEntry::default()
            },
        ]
    );
}

/// Checks that one sync lists the finished marks once across batches.
#[tokio::test]
async fn one_sync_lists_the_finished_marks_once_across_batches() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1.0/stats/status/finished"))
        .and(query_param("continuation_token", "page2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "mark_as_finished_status_list": [
                {"asin": "B0BOOK0002", "is_marked_as_finished": false}
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/1.0/stats/status/finished"))
        .and(query_param("start_date", "1970-01-01T00:00:00.000Z"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "continuation_token": "page2",
            "mark_as_finished_status_list": [
                {"asin": "B0BOOK0001", "is_marked_as_finished": true}
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_for_server(&server);
    let fields = PersonalFields {
        finished: true,
        ..PersonalFields::default()
    };
    for asin in ["B0BOOK0001", "B0BOOK0002"] {
        let params = read_params("acct-batches", &[asin], fields.clone());
        let entries = read_entries(&client, "us", &params, &[asin.to_owned()])
            .await
            .unwrap();
        assert_eq!(entries.len(), 1, "{asin}");
    }
    // Each page answered once: the second batch reused the listing.
}

/// Checks that a failed read fails the call.
#[tokio::test]
async fn a_failed_read_fails_the_call() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1.0/annotations/lastpositions"))
        .respond_with(ResponseTemplate::new(429))
        .mount(&server)
        .await;
    let client = client_for_server(&server);
    let fields = PersonalFields {
        position: true,
        ..PersonalFields::default()
    };
    let params = read_params("acct-fail", &["B0BOOK0001"], fields);
    let err = read_entries(&client, "us", &params, &["B0BOOK0001".to_owned()])
        .await
        .unwrap_err();
    assert_eq!(err.code, PluginErrorCode::RateLimited);
}

/// Checks that a read refuses another accounts credential and any cursor.
#[tokio::test]
async fn a_read_refuses_another_accounts_credential_and_any_cursor() {
    let mut params = read_params("acct-a", &["B0BOOK0001"], reads());
    params.credential = AccountCredential {
        account_id: "acct-b".into(),
        credentials: b"{}".to_vec(),
        refresh_kept_elsewhere: false,
    };
    let err = guest_read_personal_state(&params).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Unauthorized);
    params.cursor = "next".into();
    let err = guest_read_personal_state(&params).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::InvalidCursor);
}

/// A change to `asin` naming `fields`, carrying `entry`.
fn change(asin: &str, fields: PersonalFields, entry: PersonalStateEntry) -> PersonalStateChange {
    PersonalStateChange {
        fields,
        entry: PersonalStateEntry {
            product_id: asin.into(),
            ..entry
        },
    }
}

/// Checks that writes send finished marks together and reviews one by one.
#[tokio::test]
async fn writes_send_finished_marks_together_and_reviews_one_by_one() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/1.0/stats/events"))
        .and(body_json(json!({"stats": [{
            "asin": "B0BOOK0001", "asin_owned": true,
            "event_type": "ManualMarkAsFinished",
            "event_timestamp": "2025-12-16T10:09:58.000+0000",
            "local_timezone": "UTC", "store": "Audible", "length_of_book": 3_600_000,
        }]})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"message": "ok"})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/1.0/catalog/review"))
        .and(body_json(json!({"review": {
            "asin": "B0BOOK0001",
            "rating_dimensions": [{"dimension": "overall", "rating": 5}],
        }})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"review_id": "R1"})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/1.0/catalog/review"))
        .and(body_json(json!({"review": {
            "asin": "B0BOOK0003",
            "rating_dimensions": [],
            "title": "Meh",
        }})))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({"message": "no"})))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_for_server(&server);
    let both = PersonalFields {
        finished: true,
        ratings: true,
        ..PersonalFields::default()
    };
    let review = PersonalFields {
        review: true,
        ..PersonalFields::default()
    };
    let changes = vec![
        change(
            "B0BOOK0001",
            both,
            PersonalStateEntry {
                finished: FinishedState::Finished,
                finished_changed_at_unix_ms: Some(1_765_879_798_000),
                runtime_ms: Some(3_600_000),
                rating_overall: Some(5),
                rating_performance: Some(0),
                rating_story: Some(0),
                ..PersonalStateEntry::default()
            },
        ),
        // A cleared review cannot be removed on Audible.
        change(
            "B0BOOK0002",
            review.clone(),
            PersonalStateEntry {
                review_title: Some(String::new()),
                ..PersonalStateEntry::default()
            },
        ),
        change(
            "B0BOOK0003",
            review,
            PersonalStateEntry {
                review_title: Some("Meh".into()),
                ..PersonalStateEntry::default()
            },
        ),
        change(
            "not-an-asin",
            PersonalFields::default(),
            PersonalStateEntry::default(),
        ),
    ];
    let mut outcomes = write_changes(&client, "us", &changes).await.unwrap();
    outcomes.sort_by(|a, b| a.product_id.cmp(&b.product_id));
    let statuses: Vec<(&str, PersonalWriteStatus, Option<&str>)> = outcomes
        .iter()
        .map(|o| (o.product_id.as_str(), o.status, o.code.as_deref()))
        .collect();
    assert_eq!(
        statuses,
        vec![
            ("B0BOOK0001", PersonalWriteStatus::Applied, None),
            (
                "B0BOOK0002",
                PersonalWriteStatus::Refused,
                Some("unsupported")
            ),
            (
                "B0BOOK0003",
                PersonalWriteStatus::Refused,
                Some("invalid_params")
            ),
            (
                "not-an-asin",
                PersonalWriteStatus::Refused,
                Some("invalid_params")
            ),
        ]
    );
}

/// Checks that a throttled or failing audible fails the change for a retry.
#[tokio::test]
async fn a_throttled_or_failing_audible_fails_the_change_for_a_retry() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/1.0/stats/events"))
        .respond_with(ResponseTemplate::new(503))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/1.0/catalog/review"))
        .respond_with(ResponseTemplate::new(429))
        .mount(&server)
        .await;
    let client = client_for_server(&server);
    let changes = vec![change(
        "B0BOOK0001",
        PersonalFields {
            finished: true,
            ratings: true,
            ..PersonalFields::default()
        },
        PersonalStateEntry {
            finished: FinishedState::Unfinished,
            rating_overall: Some(3),
            ..PersonalStateEntry::default()
        },
    )];
    let outcomes = write_changes(&client, "us", &changes).await.unwrap();
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0].status, PersonalWriteStatus::Failed);
    // The worse of the two failures is kept: both are failures, the first
    // stays.
    assert_eq!(outcomes[0].code.as_deref(), Some("unavailable"));
}

/// Checks that the guest reads and writes every field.
#[test]
fn every_field_is_read_and_written() {
    for fields in [reads(), writes()] {
        assert!(fields.position && fields.finished && fields.ratings && fields.review);
    }
}

/// Mounts a content lookup answering `acr` for `asin`, expected `times`.
async fn mount_acr(server: &MockServer, asin: &str, acr: &str, times: u64) {
    Mock::given(method("GET"))
        .and(path(format!("/1.0/content/{asin}/metadata")))
        .and(query_param("response_groups", "content_reference"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "content_metadata": {"content_reference": {"acr": acr, "version": "1"}}
        })))
        .expect(times)
        .mount(server)
        .await;
}

/// The outcomes as (id, status, code), sorted by id.
fn summary(
    mut outcomes: Vec<PersonalWriteOutcome>,
) -> Vec<(String, PersonalWriteStatus, Option<String>)> {
    outcomes.sort_by(|a, b| a.product_id.cmp(&b.product_id));
    outcomes
        .into_iter()
        .map(|o| (o.product_id, o.status, o.code))
        .collect()
}

/// A position change for `id` at `position_ms`.
fn position_change(id: &str, position_ms: Option<u64>) -> PersonalStateChange {
    change(
        id,
        PersonalFields {
            position: true,
            ..PersonalFields::default()
        },
        PersonalStateEntry {
            position_ms,
            ..PersonalStateEntry::default()
        },
    )
}

/// Checks that a position is saved with the ACR Audible's content metadata
/// names, that the ACR is reused, and that a position that cannot be sent
/// is refused.
#[tokio::test]
async fn a_position_is_saved_with_the_titles_content_reference() {
    let server = MockServer::start().await;
    mount_acr(&server, "B0POS00001", "CR!ONE", 1).await;
    mount_acr(&server, "B0POS00002", "CR!TWO", 1).await;
    Mock::given(method("PUT"))
        .and(path("/1.0/lastpositions/B0POS00001"))
        .and(body_json(
            json!({"acr": "CR!ONE", "asin": "B0POS00001", "position_ms": 60_000}),
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/1.0/lastpositions/B0POS00001"))
        .and(body_json(
            json!({"acr": "CR!ONE", "asin": "B0POS00001", "position_ms": 0}),
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/1.0/lastpositions/B0POS00002"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_for_server(&server);
    let changes = vec![
        position_change("B0POS00001", Some(60_000)),
        position_change("B0POS00002", Some(5_000)),
        // Audible cannot clear a position: no position and no change time.
        position_change("B0POS00003", None),
        position_change("B0POS00004", Some(MAX_PERSONAL_TIMELINE_MS + 1)),
    ];
    let outcomes = write_changes(&client, "us", &changes).await.unwrap();
    assert_eq!(
        summary(outcomes),
        vec![
            ("B0POS00001".into(), PersonalWriteStatus::Applied, None),
            (
                "B0POS00002".into(),
                PersonalWriteStatus::Failed,
                Some("unavailable".into())
            ),
            (
                "B0POS00003".into(),
                PersonalWriteStatus::Refused,
                Some("unsupported".into())
            ),
            (
                "B0POS00004".into(),
                PersonalWriteStatus::Refused,
                Some("invalid_params".into())
            ),
        ]
    );
    // The ACR is kept: the next save of the title looks nothing up. A
    // restart reaches the guest as no position with a change time (the
    // wire drops a zero) and goes out as 0.
    let mut restart = position_change("B0POS00001", None);
    restart.entry.position_changed_at_unix_ms = Some(1_797_480_000_000);
    let outcomes = write_changes(&client, "us", &[restart]).await.unwrap();
    assert_eq!(outcomes[0].status, PersonalWriteStatus::Applied);
}

/// Checks that a kept ACR Audible refuses is looked up again once, and
/// that a lookup that fails or names no ACR fails the change.
#[tokio::test]
async fn a_stale_content_reference_is_looked_up_again() {
    let server = MockServer::start().await;
    keep_acr("us", "B0POS00011", Some("CR!OLD"));
    mount_acr(&server, "B0POS00011", "CR!NEW", 1).await;
    Mock::given(method("PUT"))
        .and(path("/1.0/lastpositions/B0POS00011"))
        .and(body_json(
            json!({"acr": "CR!OLD", "asin": "B0POS00011", "position_ms": 7}),
        ))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "message": "The specified ACR does not correspond to the requested ASIN"
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/1.0/lastpositions/B0POS00011"))
        .and(body_json(
            json!({"acr": "CR!NEW", "asin": "B0POS00011", "position_ms": 7}),
        ))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    // A fresh ACR Audible refuses is not retried, and not kept.
    mount_acr(&server, "B0POS00012", "CR!BAD", 1).await;
    Mock::given(method("PUT"))
        .and(path("/1.0/lastpositions/B0POS00012"))
        .respond_with(ResponseTemplate::new(400))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/1.0/content/B0POS00013/metadata"))
        .respond_with(ResponseTemplate::new(429))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/1.0/content/B0POS00014/metadata"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"content_metadata": {}})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/1.0/content/B0POS00015/metadata"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>"))
        .mount(&server)
        .await;
    let client = client_for_server(&server);
    let changes: Vec<PersonalStateChange> = [
        "B0POS00011",
        "B0POS00012",
        "B0POS00013",
        "B0POS00014",
        "B0POS00015",
    ]
    .iter()
    .map(|id| position_change(id, Some(7)))
    .collect();
    let outcomes = write_changes(&client, "us", &changes).await.unwrap();
    assert_eq!(
        summary(outcomes),
        vec![
            ("B0POS00011".into(), PersonalWriteStatus::Applied, None),
            (
                "B0POS00012".into(),
                PersonalWriteStatus::Refused,
                Some("invalid_params".into())
            ),
            (
                "B0POS00013".into(),
                PersonalWriteStatus::Failed,
                Some("rate_limited".into())
            ),
            (
                "B0POS00014".into(),
                PersonalWriteStatus::Failed,
                Some("internal".into())
            ),
            (
                "B0POS00015".into(),
                PersonalWriteStatus::Failed,
                Some("internal".into())
            ),
        ]
    );
    assert_eq!(cached_acr("us", "B0POS00011").as_deref(), Some("CR!NEW"));
    assert_eq!(cached_acr("us", "B0POS00012"), None);
}

/// Checks that a finished write forgets the listing.
#[tokio::test]
async fn a_finished_write_forgets_the_listing() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1.0/stats/status/finished"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "mark_as_finished_status_list": []
        })))
        .expect(2)
        .mount(&server)
        .await;
    let client = client_for_server(&server);
    read_finished(&client, "us", "acct-forget").await.unwrap();
    read_finished(&client, "us", "acct-forget").await.unwrap();
    forget_finished("acct-forget");
    read_finished(&client, "us", "acct-forget").await.unwrap();
}

/// Checks that calls without a matching credential or asin do nothing.
#[tokio::test]
async fn calls_without_a_matching_credential_or_asin_do_nothing() {
    let creds = AccountCredential {
        account_id: "acct-a".into(),
        credentials: b"{}".to_vec(),
        refresh_kept_elsewhere: false,
    };
    // No ASIN among the ids: nothing to ask Audible.
    let mut params = read_params("acct-a", &["nope", ""], reads());
    params.credential = creds.clone();
    assert_eq!(
        guest_read_personal_state(&params).await.unwrap(),
        ReadPersonalStateResult::default()
    );
    let write = WritePersonalStateParams {
        account_id: "acct-b".into(),
        credential: creds.clone(),
        changes: Vec::new(),
    };
    let err = guest_write_personal_state(&write).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Unauthorized);
    // A credential that is not JSON.
    let write = WritePersonalStateParams {
        account_id: "acct-a".into(),
        credential: AccountCredential {
            credentials: b"not json".to_vec(),
            ..creds
        },
        changes: Vec::new(),
    };
    let err = guest_write_personal_state(&write).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Unauthorized);
}

/// Checks that changes audible cannot save finish without a request.
#[tokio::test]
async fn changes_audible_cannot_save_finish_without_a_request() {
    // No mocks: any request would fail the change.
    let server = MockServer::start().await;
    let client = client_for_server(&server);
    let changes = vec![
        // A cleared rating only: Audible cannot clear it, so it is refused.
        change(
            "B0BOOK0001",
            PersonalFields {
                ratings: true,
                ..PersonalFields::default()
            },
            PersonalStateEntry {
                rating_overall: Some(0),
                ..PersonalStateEntry::default()
            },
        ),
        // A finished field with no mark to send.
        change(
            "B0BOOK0002",
            PersonalFields {
                finished: true,
                ..PersonalFields::default()
            },
            PersonalStateEntry::default(),
        ),
    ];
    let mut outcomes = write_changes(&client, "us", &changes).await.unwrap();
    outcomes.sort_by(|a, b| a.product_id.cmp(&b.product_id));
    let statuses: Vec<(PersonalWriteStatus, Option<&str>)> = outcomes
        .iter()
        .map(|o| (o.status, o.code.as_deref()))
        .collect();
    assert_eq!(
        statuses,
        vec![
            (PersonalWriteStatus::Refused, Some("unsupported")),
            (PersonalWriteStatus::Applied, None),
        ]
    );
}

/// Checks that refusals and replies without a review id have their own outcomes.
#[tokio::test]
async fn refusals_and_replies_without_a_review_id_have_their_own_outcomes() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/1.0/stats/events"))
        .respond_with(ResponseTemplate::new(400))
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/1.0/catalog/review"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"message": "?"})))
        .mount(&server)
        .await;
    let client = client_for_server(&server);
    let changes = vec![
        change(
            "B0BOOK0001",
            PersonalFields {
                finished: true,
                ..PersonalFields::default()
            },
            PersonalStateEntry {
                finished: FinishedState::Finished,
                ..PersonalStateEntry::default()
            },
        ),
        change(
            "B0BOOK0002",
            PersonalFields {
                ratings: true,
                ..PersonalFields::default()
            },
            PersonalStateEntry {
                rating_performance: Some(2),
                ..PersonalStateEntry::default()
            },
        ),
    ];
    let mut outcomes = write_changes(&client, "us", &changes).await.unwrap();
    outcomes.sort_by(|a, b| a.product_id.cmp(&b.product_id));
    assert_eq!(outcomes[0].status, PersonalWriteStatus::Refused);
    assert_eq!(outcomes[1].status, PersonalWriteStatus::Failed);
    assert_eq!(outcomes[1].code.as_deref(), Some("internal"));
}

/// Checks that the worse outcome of one title is kept.
#[test]
fn the_worse_outcome_of_one_title_is_kept() {
    let mut held = outcome("B0BOOK0001", PersonalWriteStatus::Applied, None, None);
    merge_outcome(
        &mut held,
        outcome(
            "B0BOOK0001",
            PersonalWriteStatus::Unknown,
            None,
            Some("late".into()),
        ),
    );
    assert_eq!(held.status, PersonalWriteStatus::Unknown);
    merge_outcome(
        &mut held,
        outcome("B0BOOK0001", PersonalWriteStatus::Refused, None, None),
    );
    assert_eq!(held.status, PersonalWriteStatus::Unknown);
    for status in [500, 503] {
        let o = refusal("B0BOOK0001", "x", StatusCode::from_u16(status).unwrap());
        assert_eq!(o.status, PersonalWriteStatus::Failed);
    }
    for (status, code) in [
        (401, PluginErrorCode::Unauthorized),
        (502, PluginErrorCode::Unavailable),
        (418, PluginErrorCode::Internal),
    ] {
        assert_eq!(
            status_error("x", StatusCode::from_u16(status).unwrap()).code,
            code
        );
    }
}

/// Checks that a read of unread fields asks nothing and a bad reply fails.
#[tokio::test]
async fn a_read_of_unread_fields_asks_nothing_and_a_bad_reply_fails() {
    let server = MockServer::start().await;
    let client = client_for_server(&server);
    let params = read_params("acct-none", &["B0BOOK0001"], PersonalFields::default());
    let entries = read_entries(&client, "us", &params, &["B0BOOK0001".to_owned()])
        .await
        .unwrap();
    assert!(entries.is_empty());

    Mock::given(method("GET"))
        .and(path("/1.0/library/reviews/B0BOOK0001"))
        .respond_with(ResponseTemplate::new(200).set_body_string("<html>"))
        .mount(&server)
        .await;
    let params = read_params(
        "acct-bad",
        &["B0BOOK0001"],
        PersonalFields {
            review: true,
            ..PersonalFields::default()
        },
    );
    let err = read_entries(&client, "us", &params, &["B0BOOK0001".to_owned()])
        .await
        .unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Internal);
}

/// A client whose API calls go to `server` with an expired token it may not
/// renew, as when another install keeps the sign-in.
fn kept_elsewhere_client(server: &MockServer) -> Client {
    let auth = Authenticator::from_value(json!({
        "country_code": "us",
        "identity": {"customer_id": "amzn1.account.TEST"},
        "bearer": {
            "access_token": "Atna|synthetic",
            "refresh_token": "Atnr|synthetic",
            "expires": 1.0
        }
    }))
    .unwrap();
    let url = url::Url::parse(&server.uri()).unwrap();
    Client::builder(auth)
        .api_base_override(url.clone())
        .auth_base_override(url)
        .forbid_token_refresh(true)
        .build()
        .unwrap()
}

/// A rating still goes out when the same change clears the review, and the
/// clear is refused; a 401 keeps the change for a retry.
#[tokio::test]
async fn a_rating_goes_out_beside_a_refused_clear_and_a_401_is_retried() {
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path("/1.0/catalog/review"))
        .and(body_json(json!({"review": {
            "asin": "B0BOOK0001",
            "rating_dimensions": [{"dimension": "overall", "rating": 4}],
        }})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"review_id": "R1"})))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/1.0/stats/events"))
        .respond_with(ResponseTemplate::new(401))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_for_server(&server);
    let changes = vec![
        change(
            "B0BOOK0001",
            PersonalFields {
                ratings: true,
                review: true,
                ..PersonalFields::default()
            },
            PersonalStateEntry {
                rating_overall: Some(4),
                ..PersonalStateEntry::default()
            },
        ),
        change(
            "B0BOOK0002",
            PersonalFields {
                finished: true,
                ..PersonalFields::default()
            },
            PersonalStateEntry {
                finished: FinishedState::Unfinished,
                ..PersonalStateEntry::default()
            },
        ),
    ];
    let mut outcomes = write_changes(&client, "us", &changes).await.unwrap();
    outcomes.sort_by(|a, b| a.product_id.cmp(&b.product_id));
    let statuses: Vec<(PersonalWriteStatus, Option<&str>)> = outcomes
        .iter()
        .map(|o| (o.status, o.code.as_deref()))
        .collect();
    assert_eq!(
        statuses,
        vec![
            (PersonalWriteStatus::Refused, Some("unsupported")),
            (PersonalWriteStatus::Failed, Some("unauthorized")),
        ]
    );
}

/// An expired token another install keeps fails the whole call, so the host
/// asks that keeper, when nothing was saved yet.
#[tokio::test]
async fn an_expired_token_kept_elsewhere_fails_the_whole_write() {
    let server = MockServer::start().await;
    let client = kept_elsewhere_client(&server);
    for fields in [
        PersonalFields {
            finished: true,
            ..PersonalFields::default()
        },
        PersonalFields {
            ratings: true,
            ..PersonalFields::default()
        },
        PersonalFields {
            position: true,
            ..PersonalFields::default()
        },
    ] {
        let changes = vec![change(
            "B0BOOK0001",
            fields,
            PersonalStateEntry {
                finished: FinishedState::Finished,
                rating_overall: Some(3),
                position_ms: Some(1_000),
                ..PersonalStateEntry::default()
            },
        )];
        let err = write_changes(&client, "us", &changes).await.unwrap_err();
        assert_eq!(err.code, PluginErrorCode::Unauthorized, "{err:?}");
    }
    assert!(server.received_requests().await.unwrap().is_empty());
}

/// A listing that names a page it already gave, or a token that cannot be
/// sent, fails and is not kept; a listing is kept per marketplace.
#[tokio::test]
async fn a_finished_listing_that_cannot_end_fails_and_is_not_kept() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1.0/stats/status/finished"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "continuation_token": "again",
            "mark_as_finished_status_list": []
        })))
        .expect(4)
        .mount(&server)
        .await;
    let client = client_for_server(&server);
    for _ in 0..2 {
        let err = read_finished(&client, "us", "acct-loop").await.unwrap_err();
        assert!(err.message.contains("already read"), "{err:?}");
    }

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1.0/stats/status/finished"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "continuation_token": "has space",
            "mark_as_finished_status_list": []
        })))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_for_server(&server);
    let err = read_finished(&client, "us", "acct-bad-token")
        .await
        .unwrap_err();
    assert!(err.message.contains("cannot be read"), "{err:?}");

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1.0/stats/status/finished"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "mark_as_finished_status_list": []
        })))
        .expect(2)
        .mount(&server)
        .await;
    let client = client_for_server(&server);
    for marketplace in ["us", "us", "uk", "uk"] {
        read_finished(&client, marketplace, "acct-markets")
            .await
            .unwrap();
    }
}

/// A change cut off by the call's budget says whether it may have been
/// saved.
#[test]
fn changes_past_the_budget_say_whether_they_were_sent() {
    let pending = timed_out("B0BOOK0001");
    assert_eq!(pending.status, PersonalWriteStatus::Unknown);
    let unsent = not_sent("B0BOOK0002");
    assert_eq!(unsent.status, PersonalWriteStatus::Failed);
    assert_eq!(unsent.code.as_deref(), Some("unavailable"));
}

/// An unrated performance rating Audible holds is a clear it cannot save:
/// the overall rating still goes out and the change is refused; when
/// Audible's review cannot be read the change waits for a retry.
#[tokio::test]
async fn a_cleared_sub_rating_audible_holds_is_refused() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1.0/library/reviews/B0BOOK0001"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "review_list": [{"ratings": {"overall_rating": 3, "performance_rating": 4}}]
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/1.0/library/reviews/B0BOOK0002"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path("/1.0/catalog/review"))
        .and(body_json(json!({"review": {
            "asin": "B0BOOK0001",
            "rating_dimensions": [{"dimension": "overall", "rating": 5}],
        }})))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"review_id": "R1"})))
        .expect(1)
        .mount(&server)
        .await;
    let client = client_for_server(&server);
    let ratings = PersonalFields {
        ratings: true,
        ..PersonalFields::default()
    };
    let entry = PersonalStateEntry {
        rating_overall: Some(5),
        rating_performance: Some(0),
        ..PersonalStateEntry::default()
    };
    let changes = vec![
        change("B0BOOK0001", ratings.clone(), entry.clone()),
        change("B0BOOK0002", ratings, entry),
    ];
    let mut outcomes = write_changes(&client, "us", &changes).await.unwrap();
    outcomes.sort_by(|a, b| a.product_id.cmp(&b.product_id));
    let statuses: Vec<(PersonalWriteStatus, Option<&str>)> = outcomes
        .iter()
        .map(|o| (o.status, o.code.as_deref()))
        .collect();
    assert_eq!(
        statuses,
        vec![
            (PersonalWriteStatus::Refused, Some("unsupported")),
            (PersonalWriteStatus::Failed, Some("unavailable")),
        ]
    );
}

/// Checks that positions are read at most 25 ASINs a request, as Audible
/// allows, and merged across requests.
#[tokio::test]
async fn positions_are_read_twenty_five_titles_at_a_time() {
    let server = MockServer::start().await;
    let asins: Vec<String> = (0..30).map(|n| format!("B0CHUNK{n:03}")).collect();
    for chunk in asins.chunks(25) {
        let annots: Vec<serde_json::Value> = chunk
            .iter()
            .map(|asin| {
                json!({"asin": asin, "last_position_heard": {
                    "position_ms": 1000, "status": "Exists",
                    "last_updated": "2026-12-17 04:00:36.246"}})
            })
            .collect();
        Mock::given(method("GET"))
            .and(path("/1.0/annotations/lastpositions"))
            .and(query_param("asins", chunk.join(",")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "asin_last_position_heard_annots": annots
            })))
            .expect(1)
            .mount(&server)
            .await;
    }
    let client = client_for_server(&server);
    let positions = read_positions(&client, "us", &asins).await.unwrap();
    assert_eq!(positions.len(), 30);
    assert_eq!(positions["B0CHUNK029"].0, 1000);
}
