//! Mocked Audible API tests (wiremock) for CI — no live network.

// Test code: unwrap/expect and plain casts are fine here.
#![allow(clippy::unwrap_used)]

use audible_rs::api::client::Client;
use audible_rs::auth::Authenticator;
use bookclerk_plugin_source_audible::{
    collect_account_books, deregister_device, fetch_chapter_info, request_content_license,
    summarize_license, Bitrate,
};
use url::Url;
use wiremock::matchers::{
    body_json, body_partial_json, body_string_contains, header, method, path, query_param,
};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn synthetic_client(server: &MockServer) -> Client {
    let auth = Authenticator::from_value(serde_json::json!({
        "country_code": "us",
        "identity": {"customer_id": "amzn1.account.TEST"},
        "bearer": {
            "access_token": "Atna|synthetic",
            "refresh_token": "Atnr|synthetic",
            "expires": 9999999999.0
        }
    }))
    .unwrap();
    let url = Url::parse(&server.uri()).unwrap();
    Client::builder(auth)
        .api_base_override(url.clone())
        .auth_base_override(url)
        .build()
        .unwrap()
}

fn library_item(asin: &str, title: &str) -> serde_json::Value {
    serde_json::json!({
        "asin": asin,
        "title": title,
        "status": "Active",
        "authors": [{"name": "Test Author"}],
        "narrators": [{"name": "Test Narrator"}],
    })
}

#[tokio::test]
async fn license_grant_is_summarized() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/1.0/content/B00EXAMPLE1/licenserequest"))
        .and(body_string_contains("Adrm"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "content_license": {
                "status_code": "Granted",
                "asin": "B00EXAMPLE1",
                "drm_type": "Adrm",
                "license_response": "BASE64VOUCHER==",
                "content_metadata": {
                    "content_url": {"offline_url": "https://cds.example/x.aaxc?Policy=abc"},
                    "content_reference": {
                        "content_format": "AAX_44_64",
                        "content_size_in_bytes": 42u64
                    }
                }
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = synthetic_client(&server);
    let license = request_content_license(&client, "us", "B00EXAMPLE1", Bitrate::High)
        .await
        .unwrap();
    let summary = summarize_license(&license);
    assert!(summary.granted);
    assert!(summary.has_voucher);
    assert_eq!(summary.drm_type.as_deref(), Some("Adrm"));
    assert_eq!(summary.content_size, Some(42));
}

#[tokio::test]
async fn license_denial_surfaces_message() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/1.0/content/B00DENIED01/licenserequest"))
        .and(body_partial_json(serde_json::json!({"quality": "Normal"})))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "content_license": {
                "status_code": "Denied",
                "asin": "B00DENIED01",
                "message": "Customer does not own this content.",
                "content_metadata": {}
            }
        })))
        .mount(&server)
        .await;

    let client = synthetic_client(&server);
    let license = request_content_license(&client, "us", "B00DENIED01", Bitrate::Normal)
        .await
        .unwrap();
    let summary = summarize_license(&license);
    assert!(!summary.granted);
    assert_eq!(
        summary.denial_message.as_deref(),
        Some("Customer does not own this content.")
    );
}

#[tokio::test]
async fn license_000307_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/1.0/content/B00WIDEVINE/licenserequest"))
        .respond_with(ResponseTemplate::new(403).set_body_json(serde_json::json!({
            "error_code": "000307",
            "message": "Unable to retrieve asset details"
        })))
        .mount(&server)
        .await;

    let client = synthetic_client(&server);
    let err = request_content_license(&client, "us", "B00WIDEVINE", Bitrate::High)
        .await
        .unwrap_err();
    assert!(err.is_no_aaxc_asset(), "expected NoAaxcAsset, got: {err}");
}

#[tokio::test]
async fn scan_account_returns_one_row_per_library_title() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1.0/library"))
        .and(query_param("status", "Active"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "items": [
                library_item("B00EXAMPLE1", "First Book"),
                library_item("B00EXAMPLE2", "Second Book"),
            ]
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = synthetic_client(&server);
    let (rows, pages) = collect_account_books(&client, "amzn1.account.TEST", "us", 50, true, true)
        .await
        .unwrap();

    assert_eq!(pages, 1);
    let titles: Vec<(&str, &str)> = rows
        .iter()
        .map(|row| (row.product_id.as_str(), row.title.as_str()))
        .collect();
    assert_eq!(
        titles,
        [
            ("B00EXAMPLE1", "First Book"),
            ("B00EXAMPLE2", "Second Book")
        ]
    );
    assert!(rows
        .iter()
        .all(|row| row.account_id == "amzn1.account.TEST"));
}

#[tokio::test]
async fn scan_rows_carry_structured_records() {
    use bookclerk_plugin_sdk::{
        Abridgement, CreditRole, Explicitness, ExpressionKind, IdentifierScheme, MediaKind,
        WorkKind,
    };

    let server = MockServer::start().await;
    let mut episode = library_item("B0EPISODE1", "Pilot");
    episode["content_delivery_type"] = serde_json::json!("PodcastEpisode");
    episode["relationships"] = serde_json::json!([
        {"asin": "B0SHOW", "relationship_to_product": "parent", "relationship_type": "podcast"}
    ]);
    let mut book = library_item("B0BOOK1", "Mistborn");
    book["authors"] = serde_json::json!([{"name": "Brandon Sanderson"}, {"name": " "}]);
    book["isbn"] = serde_json::json!("9781427209955");
    book["is_abridged"] = serde_json::json!(false);
    book["is_adult_product"] = serde_json::json!(true);
    book["language"] = serde_json::json!("english");
    book["series"] = serde_json::json!([
        {"asin": "B0SERIES1", "title": "Mistborn", "sequence": "1"},
        {"asin": "B0SERIES2", "title": "Cosmere", "sequence": ""}
    ]);
    Mock::given(method("GET"))
        .and(path("/1.0/library"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(serde_json::json!({ "items": [episode, book] })),
        )
        .mount(&server)
        .await;

    let client = synthetic_client(&server);
    let (rows, _) = collect_account_books(&client, "amzn1.account.TEST", "uk", 50, true, true)
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);

    let episode = &rows[0];
    assert_eq!(episode.work_kind, WorkKind::Podcast);
    assert_eq!(episode.expression_kind, ExpressionKind::OriginalAudio);
    assert_eq!(episode.media_kind, MediaKind::Audio);
    assert_eq!(episode.parent_product_id.as_deref(), Some("B0SHOW"));
    assert_eq!(episode.abridgement, Abridgement::Unknown);
    assert_eq!(episode.explicitness, Explicitness::Unknown);

    let book = &rows[1];
    assert_eq!(book.work_kind, WorkKind::Book);
    assert_eq!(book.expression_kind, ExpressionKind::Narration);
    assert_eq!(book.media_kind, MediaKind::Audio);
    assert_eq!(book.parent_product_id, None);
    assert_eq!(book.abridgement, Abridgement::Unabridged);
    assert_eq!(book.explicitness, Explicitness::Explicit);
    assert_eq!(book.language.as_deref(), Some("english"));
    let authors: Vec<&str> = book
        .credits
        .iter()
        .filter(|c| c.role == CreditRole::Author)
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(authors, ["Brandon Sanderson"]);
    assert!(book
        .credits
        .iter()
        .any(|c| c.role == CreditRole::Narrator && c.name == "Test Narrator"));
    let asin = &book.identifiers[0];
    assert_eq!(
        (
            asin.scheme,
            asin.value.as_str(),
            asin.marketplace.as_deref()
        ),
        (IdentifierScheme::Asin, "B0BOOK1", Some("uk"))
    );
    assert_eq!(book.identifiers[1].scheme, IdentifierScheme::Isbn);
    assert_eq!(book.series_entries.len(), 2);
    assert_eq!(
        book.series_entries[0].store_series_id.as_deref(),
        Some("B0SERIES1")
    );
    assert_eq!(book.series_entries[1].position, None);
}

#[tokio::test]
async fn chapter_metadata_is_fetched() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1.0/content/B00EXAMPLE1/metadata"))
        .and(query_param("quality", "High"))
        .and(query_param("drm_type", "Adrm"))
        .and(query_param("chapter_titles_type", "Tree"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "content_metadata": {
                "chapter_info": {
                    "chapters": [
                        {"title": "Intro", "start_offset_ms": 0},
                        {"title": "Chapter 1", "start_offset_ms": 60000}
                    ]
                }
            }
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = synthetic_client(&server);
    let info = fetch_chapter_info(&client, "us", "B00EXAMPLE1", Bitrate::High, "tree")
        .await
        .unwrap();
    assert_eq!(
        info.get("chapters")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(2)
    );
}

#[tokio::test]
async fn revoke_deregisters_only_this_device() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/auth/deregister"))
        .and(header("x-amz-access-token", "Atna|synthetic"))
        .and(body_json(serde_json::json!({
            "deregister_all_existing_accounts": false
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
        .expect(1)
        .mount(&server)
        .await;

    let client = synthetic_client(&server);
    deregister_device(&client).await.unwrap();
}

#[tokio::test]
async fn revoke_reports_a_rejected_deregistration() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/auth/deregister"))
        .respond_with(ResponseTemplate::new(403))
        .expect(1)
        .mount(&server)
        .await;

    let client = synthetic_client(&server);
    assert!(deregister_device(&client).await.is_err());
}

#[tokio::test]
async fn delta_pages_ask_for_changes_since_the_state_token_and_report_removals() {
    use bookclerk_plugin_source_audible::{fetch_library_page, LibraryPageRequest};

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1.0/library"))
        .and(query_param("status", "Active,Revoked"))
        .and(query_param("state_token", "1700000000000"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Continuation-Token", "next-1")
                .insert_header("State-Token", "1800000000000")
                .set_body_json(serde_json::json!({
                    "items": [library_item("B00NEW", "New Book")],
                    "removed_asins": ["B00GONE"],
                })),
        )
        .expect(1)
        .mount(&server)
        .await;

    let client = synthetic_client(&server);
    let rows = fetch_library_page(
        &client,
        "acct",
        "us",
        &LibraryPageRequest {
            state_token: Some("1700000000000".into()),
            page_size: 50,
            import_episodes: true,
            import_plus_titles: true,
            ..LibraryPageRequest::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(rows.books.len(), 1);
    assert_eq!(rows.books[0].account_id, "acct");
    assert_eq!(rows.removed, ["B00GONE"]);
    assert_eq!(rows.next_continuation.as_deref(), Some("next-1"));
    assert_eq!(rows.state_token.as_deref(), Some("1800000000000"));
}

#[tokio::test]
async fn a_resumed_page_sends_its_continuation_token() {
    use bookclerk_plugin_source_audible::{fetch_library_page, LibraryPageRequest};

    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1.0/library"))
        .and(query_param("status", "Active"))
        .and(query_param("continuation_token", "next-1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "items": [library_item("B00TWO", "Second")],
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = synthetic_client(&server);
    let rows = fetch_library_page(
        &client,
        "acct",
        "us",
        &LibraryPageRequest {
            continuation: Some("next-1".into()),
            page_size: 50,
            ..LibraryPageRequest::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(rows.books[0].product_id, "B00TWO");
    assert!(rows.removed.is_empty());
    assert!(rows.next_continuation.is_none());
}

#[tokio::test]
async fn library_rows_carry_the_titles_summary_and_cover_and_skip_series_placeholders() {
    use bookclerk_plugin_source_audible::{fetch_library_page, LibraryPageRequest};

    let mut with_publisher_summary = library_item("B00SUM1", "Red Rising");
    with_publisher_summary["publisher_summary"] = "<p>Darrow is a Red.</p>".into();
    with_publisher_summary["merchandising_summary"] = "Short pitch.".into();
    let mut merchandising_only = library_item("B00SUM2", "Golden Son");
    merchandising_only["publisher_summary"] = "  ".into();
    merchandising_only["merchandising_summary"] = "<p>Darrow rises.</p>".into();
    // A series placeholder Audible files ahead of a real edition is no title.
    with_publisher_summary["product_images"] = serde_json::json!({
        "500": "https://m.media-amazon.com/images/I/red._SL500_.jpg",
        "1215": "https://m.media-amazon.com/images/I/red._SL1215_.jpg",
    });
    let mut placeholder = library_item("B073FFWWWS", "The Hero of Ages");
    placeholder["publisher_name"] = "ZZZ \u{2013} Series Advisor Placeholder".into();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1.0/library"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "items": [
                with_publisher_summary,
                merchandising_only,
                library_item("B00SUM3", "Morning Star"),
                placeholder,
            ],
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = synthetic_client(&server);
    let rows = fetch_library_page(
        &client,
        "acct",
        "us",
        &LibraryPageRequest {
            page_size: 50,
            ..LibraryPageRequest::default()
        },
    )
    .await
    .unwrap();
    let descriptions: Vec<_> = rows
        .books
        .iter()
        .map(|book| book.description.as_deref())
        .collect();
    assert_eq!(
        descriptions,
        [
            Some("<p>Darrow is a Red.</p>"),
            Some("<p>Darrow rises.</p>"),
            None
        ]
    );
    let covers: Vec<_> = rows
        .books
        .iter()
        .map(|book| book.cover_url.as_deref())
        .collect();
    assert_eq!(
        covers,
        [
            Some("https://m.media-amazon.com/images/I/red._SL500_.jpg"),
            None,
            None
        ]
    );
}

/// Each library row says on what terms the account holds it and whether
/// it can play it now, from Audible's `customer_rights`: a Plus title that
/// left the catalog stays a row, marked ended.
#[tokio::test]
async fn library_rows_carry_the_accounts_terms_and_access() {
    use bookclerk_plugin_sdk::{HoldingAccess, ScanEntitlement};
    use bookclerk_plugin_source_audible::{fetch_library_page, LibraryPageRequest};

    let rights = |asin: &str, title: &str, now: bool, forever: bool| {
        let mut item = library_item(asin, title);
        item["customer_rights"] = serde_json::json!({
            "is_consumable": now,
            "is_consumable_offline": now,
            "is_consumable_indefinitely": forever,
        });
        item
    };
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1.0/library"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "items": [
                rights("B00OWN", "Children of Memory", true, true),
                rights("B00PLUS", "The Space Within", true, false),
                rights("B00GONE", "Red Rising", false, false),
                rights("B00SOON", "Light Bringer", false, true),
                library_item("B00UNSAID", "Morning Star"),
            ],
        })))
        .expect(1)
        .mount(&server)
        .await;

    let client = synthetic_client(&server);
    let rows = fetch_library_page(
        &client,
        "acct",
        "us",
        &LibraryPageRequest {
            page_size: 50,
            import_plus_titles: true,
            ..LibraryPageRequest::default()
        },
    )
    .await
    .unwrap();
    let terms: Vec<_> = rows
        .books
        .iter()
        .map(|book| (book.product_id.as_str(), book.entitlement, book.access))
        .collect();
    assert_eq!(
        terms,
        [
            (
                "B00OWN",
                ScanEntitlement::Purchase,
                HoldingAccess::Available
            ),
            (
                "B00PLUS",
                ScanEntitlement::Membership,
                HoldingAccess::Available
            ),
            ("B00GONE", ScanEntitlement::Membership, HoldingAccess::Ended),
            // A bought title that cannot play yet (a pre-order) is not ended.
            (
                "B00SOON",
                ScanEntitlement::Purchase,
                HoldingAccess::Unspecified
            ),
            (
                "B00UNSAID",
                ScanEntitlement::Unspecified,
                HoldingAccess::Unspecified
            ),
        ]
    );
}
