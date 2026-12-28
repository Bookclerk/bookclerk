//! Tests for [`super`], driven through the router.

use axum::http::{header, StatusCode};
use bookclerk_library::notifications::{DestinationKind, NewDestination, PatronOffer};
use bookclerk_library::unsubscribe::{mint, UnsubscribeKey, UnsubscribeScope};
use bookclerk_library::{LibraryStore, UserRole};

/// The operator token of these tests.
const TOKEN: &str = "op-token-unsubscribe";

/// A reply: status, the headers that matter here, and the body text.
struct Reply {
    /// Status code.
    status: StatusCode,
    /// `Content-Security-Policy`, when set.
    csp: Option<String>,
    /// `Cache-Control`, when set.
    cache: Option<String>,
    /// The body as text.
    body: String,
}

/// Sends `method uri` with no credentials and `body` under `content_type`.
async fn send(
    app: &axum::Router,
    method: &str,
    uri: &str,
    content_type: Option<&str>,
    body: &str,
) -> Reply {
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let mut request = axum::http::Request::builder().method(method).uri(uri);
    if let Some(content_type) = content_type {
        request = request.header(header::CONTENT_TYPE, content_type);
    }
    let response = app
        .clone()
        .oneshot(
            request
                .body(axum::body::Body::from(body.to_string()))
                .expect("request"),
        )
        .await
        .expect("response");
    let header_text = |name: header::HeaderName| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let (status, csp, cache) = (
        response.status(),
        header_text(header::CONTENT_SECURITY_POLICY),
        header_text(header::CACHE_CONTROL),
    );
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    Reply {
        status,
        csp,
        cache,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

/// The form body RFC 8058 requires.
const ONE_CLICK: &str = "List-Unsubscribe=One-Click";

/// The form content type.
const FORM: Option<&str> = Some("application/x-www-form-urlencoded");

/// A patron with one personal address on a default-on notifier for
/// `echo:book_new`; answers the patron and the address.
async fn patron_with_address(library: &LibraryStore) -> (i64, String) {
    let patron = library
        .create_user(UserRole::Member, Some("Pat"), None)
        .await
        .expect("patron")
        .id;
    let address = library
        .create_notify_destination(&NewDestination {
            plugin_instance_id: "email-1".into(),
            kind: DestinationKind::Personal,
            user_id: Some(patron),
            label: "Mail".into(),
            address_json: r#"{"email":"pat@example.com"}"#.into(),
        })
        .await
        .expect("address")
        .id;
    library
        .set_patron_offers(
            "echo:book_new",
            &[PatronOffer {
                plugin_instance_id: "email-1".into(),
                default_on: true,
                min_role: bookclerk_library::UserRole::Member,
            }],
        )
        .await
        .expect("offers");
    (patron, address)
}

/// The link path for `scope`, under the library's key.
fn link(scope: &UnsubscribeScope) -> String {
    let dek = bookclerk_library::require_master_key(None).expect("process key");
    let token = mint(&UnsubscribeKey::from_master(&dek), scope, 1).expect("token");
    format!("/unsubscribe/{token}")
}

#[tokio::test]
async fn the_page_asks_first_and_the_one_click_post_turns_the_type_off() {
    let (_state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let (patron, address) = patron_with_address(&library).await;
    let uri = link(&UnsubscribeScope {
        patron,
        destination_id: address.parse().expect("uuid"),
        notification_type: "echo:book_new".into(),
    });

    // Opening the link changes nothing; it shows the button.
    let page = send(&app, "GET", &uri, None, "").await;
    assert_eq!(page.status, StatusCode::OK);
    assert!(
        page.body.contains(r#"<form method="post">"#),
        "{}",
        page.body
    );
    assert!(page
        .body
        .contains(r#"name="List-Unsubscribe" value="One-Click""#));
    assert!(page
        .csp
        .as_deref()
        .unwrap_or("")
        .contains("form-action 'self'"));
    assert_eq!(
        page.cache.as_deref(),
        Some("no-store, no-cache, must-revalidate")
    );
    assert!(library
        .patron_choices(patron)
        .await
        .expect("choices")
        .is_empty());

    // A POST that is not the one-click request changes nothing.
    let refused = send(&app, "POST", &uri, FORM, "List-Unsubscribe=No").await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let refused = send(&app, "POST", &uri, Some("application/json"), ONE_CLICK).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(library
        .patron_choices(patron)
        .await
        .expect("choices")
        .is_empty());

    // The one-click POST saves the defaults minus this address; a repeat
    // is the same.
    for _ in 0..2 {
        let done = send(&app, "POST", &uri, FORM, ONE_CLICK).await;
        assert_eq!(done.status, StatusCode::OK);
        assert!(done.body.contains("unsubscribed"), "{}", done.body);
        let choices = library.patron_choices(patron).await.expect("choices");
        assert_eq!(choices.len(), 1);
        assert_eq!(choices[0].notification_type, "echo:book_new");
        assert!(choices[0].enabled);
        assert!(choices[0].destination_ids.is_empty());
    }
}

#[tokio::test]
async fn a_link_that_cannot_be_used_gets_the_neutral_page_and_counts_against_the_client() {
    let (_state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let (patron, address) = patron_with_address(&library).await;

    // A token for an address that is not the patron's: neutral, nothing
    // written.
    let other = library
        .create_user(UserRole::Member, Some("Sam"), None)
        .await
        .expect("other")
        .id;
    let foreign = link(&UnsubscribeScope {
        patron: other,
        destination_id: address.parse().expect("uuid"),
        notification_type: "echo:book_new".into(),
    });
    let reply = send(&app, "POST", &foreign, FORM, ONE_CLICK).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.body.contains("can't be used"), "{}", reply.body);
    assert!(library
        .patron_choices(other)
        .await
        .expect("choices")
        .is_empty());
    assert!(library
        .patron_choices(patron)
        .await
        .expect("choices")
        .is_empty());

    // A token that does not open: neutral, until the client is throttled.
    let bad_post = send(&app, "POST", "/unsubscribe/not-a-token", FORM, ONE_CLICK).await;
    assert_eq!(bad_post.status, StatusCode::OK);
    assert!(bad_post.body.contains("can't be used"), "{}", bad_post.body);
    let mut throttled = false;
    for _ in 0..50 {
        let reply = send(&app, "GET", "/unsubscribe/not-a-token", None, "").await;
        if reply.status == StatusCode::TOO_MANY_REQUESTS {
            throttled = true;
            break;
        }
        assert_eq!(reply.status, StatusCode::OK);
        assert!(reply.body.contains("can't be used"));
    }
    assert!(throttled, "bad tokens are throttled");
    // Once throttled, both routes refuse before opening anything, even a
    // good link.
    let good = link(&UnsubscribeScope {
        patron,
        destination_id: address.parse().expect("uuid"),
        notification_type: "echo:book_new".into(),
    });
    let reply = send(&app, "GET", &good, None, "").await;
    assert_eq!(reply.status, StatusCode::TOO_MANY_REQUESTS);
    let reply = send(&app, "POST", &good, FORM, ONE_CLICK).await;
    assert_eq!(reply.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(library
        .patron_choices(patron)
        .await
        .expect("choices")
        .is_empty());
    // The throttle is its own bucket: signing in is still answered.
    let login = send(
        &app,
        "POST",
        "/api/auth/login",
        Some("application/json"),
        &format!(r#"{{"token":"{TOKEN}"}}"#),
    )
    .await;
    assert_ne!(login.status, StatusCode::TOO_MANY_REQUESTS);
}
