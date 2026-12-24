//! `fetch_contributor` against a mock catalog: the request it sends, and
//! what it makes of a known, an unknown and a failing author.
// Test code: a failed assertion is the test failing, not a documented panic.
#![allow(clippy::missing_panics_doc)]

use bookclerk_audible_catalog::{fetch_contributor, public_http_client};
use wiremock::matchers::{method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
#[allow(clippy::expect_used)]
async fn an_author_is_read_in_the_marketplace_language() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/1.0/catalog/contributors/B000AP9A6K"))
        // Without a locale Audible refuses the request.
        .and(query_param("locale", "de-DE"))
        .respond_with(ResponseTemplate::new(200).set_body_string(
            r#"{"contributor":{"bio":"Ann schreibt.","name":"Ann","profile_image_url":"https://images.example/a.jpg"}}"#,
        ))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/1.0/catalog/contributors/B0BROKEN01"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let http = public_http_client().expect("client");
    let origin = server.uri();
    let known = fetch_contributor(&http, &origin, "de", " b000ap9a6k ")
        .await
        .expect("answer")
        .expect("known");
    assert_eq!(known.biography.as_deref(), Some("Ann schreibt."));
    assert_eq!(
        known.image_url.as_deref(),
        Some("https://images.example/a.jpg")
    );
    assert_eq!(
        fetch_contributor(&http, &origin, "us", "B0UNKNOWN1")
            .await
            .expect("answer"),
        None
    );
    assert_eq!(
        fetch_contributor(&http, &origin, "us", "nope")
            .await
            .expect("no request"),
        None
    );
    assert!(fetch_contributor(&http, &origin, "us", "B0BROKEN01")
        .await
        .is_err());
}
