//! Tests of the evidence review routes, driven through the router.

use axum::http::{header, StatusCode};
use bookclerk_library::{EvidenceSource, EvidenceVerdict, LibraryStore, MismatchReason, NewBook};

/// The operator token of these tests.
const TOKEN: &str = "op-token-evidence";

/// Scans `title` (product `asin`) onto account `acct` and returns its
/// edition.
async fn scan(library: &LibraryStore, asin: &str, title: &str) -> String {
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let saved = library
        .upsert_book(&NewBook::minimal(asin, "acct", "us", title))
        .await
        .expect("book");
    library
        .edition_of_holding(&saved.holding_id)
        .await
        .expect("edition read")
        .expect("a scanned title has an edition")
}

/// Sends `method uri` as the operator or with `cookie`.
async fn call(
    app: &axum::Router,
    cookie: Option<&str>,
    method: &str,
    uri: &str,
) -> (StatusCode, serde_json::Value) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let mut request = axum::http::Request::builder().method(method).uri(uri);
    request = match cookie {
        Some(cookie) => request.header(header::COOKIE, cookie),
        None => request.header(header::AUTHORIZATION, format!("Bearer {TOKEN}")),
    };
    let body = if method == "POST" {
        request = request.header(header::CONTENT_TYPE, "application/json");
        axum::body::Body::from("{}")
    } else {
        axum::body::Body::empty()
    };
    let response = app
        .clone()
        .oneshot(request.body(body).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
    (status, json)
}

#[tokio::test]
async fn an_administrator_reviews_a_mismatch_and_a_member_cannot() {
    let (_state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let edition = scan(&library, "B0EV1", "Dune").await;
    library
        .record_evidence_check(
            &edition,
            &EvidenceSource::Delivery("delivery-1".into()),
            EvidenceVerdict::Mismatch,
            &[MismatchReason::Runtime],
        )
        .await
        .expect("check");
    let sha: String = std::iter::repeat_n('c', 64).collect();
    library
        .record_embedded_cover(&edition, "delivery-1", &sha)
        .await
        .expect("cover");

    let member = crate::auth::tests::portal_cookie_for(&library, "test", "member-ext").await;
    let (status, _) = call(&app, Some(&member), "GET", "/api/library/evidence/review").await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let admin = crate::auth::tests::portal_cookie_for(&library, "test", "administrator-ext").await;
    let (status, json) = call(&app, Some(&admin), "GET", "/api/library/evidence/review").await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["checks"][0]["edition_id"], edition.as_str());
    assert_eq!(json["checks"][0]["reasons"], serde_json::json!(["runtime"]));
    assert_eq!(json["checks"][0]["needs_review"], true);

    let uri = format!("/api/library/editions/{edition}/evidence");
    let (status, json) = call(&app, None, "GET", &uri).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["checks"][0]["source_kind"], "delivery");
    assert_eq!(json["embedded_covers"][0]["image_sha256"], sha.as_str());

    let (status, json) = call(&app, Some(&admin), "POST", &format!("{uri}/reviewed")).await;
    assert_eq!(status, StatusCode::OK, "{json}");
    assert_eq!(json["marked"], 1);
    let (_, json) = call(&app, None, "GET", "/api/library/evidence/review?limit=5").await;
    assert_eq!(json["checks"], serde_json::json!([]));

    let (status, _) = call(&app, None, "GET", "/api/library/editions/missing/evidence").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(
        &app,
        None,
        "POST",
        "/api/library/editions/missing/evidence/reviewed",
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
