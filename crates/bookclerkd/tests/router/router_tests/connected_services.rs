//! Tests of the connected services routes, driven through the router.

use axum::http::{header, StatusCode};
use bookclerk_plugin_abi::{ActivityChange, ActivityEdit, BookRef, WishAdd};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

/// The operator token of these tests.
pub(super) const TOKEN: &str = "op-token-connected";

/// The plugin that asks for links.
const PLUGIN: &str = "local:discord";

/// Sends `method uri` with `body`, as the operator or with `cookie`.
pub(super) async fn call(
    app: &axum::Router,
    cookie: Option<&str>,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut request = axum::http::Request::builder().method(method).uri(uri);
    request = match cookie {
        Some(cookie) => request.header(header::COOKIE, cookie),
        None => request.header(header::AUTHORIZATION, format!("Bearer {TOKEN}")),
    };
    let body = body.map_or_else(axum::body::Body::empty, |body| {
        axum::body::Body::from(body.to_string())
    });
    let request = request
        .header(header::CONTENT_TYPE, "application/json")
        .body(body)
        .expect("request");
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A new patron's session cookie.
pub(super) async fn patron(library: &bookclerk_library::LibraryStore, external: &str) -> String {
    library
        .upsert_portal_identity("test", external, Some(external))
        .await
        .expect("a patron");
    crate::auth::tests::portal_cookie_for(library, "test", external).await
}

/// The list's address.
const LIST: &str = "/api/me/connected-services";

#[tokio::test]
async fn a_patron_confirms_an_address_once_and_can_remove_the_link() {
    let (_state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let riley = patron(&library, "riley-ext").await;
    let sam = patron(&library, "sam-ext").await;
    let link = library
        .new_patron_link(PLUGIN, "42", "@riley on Discord")
        .await
        .expect("a link");
    let token = json!({ "token": link.token.expose() });

    let pending = format!("{LIST}/pending");
    let confirm = format!("{LIST}/confirm");
    let remove = format!("{LIST}/remove");
    let (status, asked) = call(&app, Some(&riley), "POST", &pending, Some(token.clone())).await;
    assert_eq!(status, StatusCode::OK, "{asked}");
    assert_eq!(asked["label"], "@riley on Discord");
    // Nothing is installed in the harness, so the plugin goes by its key.
    assert_eq!(asked["plugin_name"], PLUGIN);
    let (_, before) = call(&app, Some(&riley), "GET", LIST, None).await;
    assert_eq!(
        before,
        json!({ "accounts": [], "changes": [] }),
        "reading links nothing"
    );

    let (status, _) = call(&app, Some(&riley), "POST", &confirm, Some(token.clone())).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    for (cookie, uri) in [(&riley, &pending), (&sam, &pending), (&sam, &confirm)] {
        let (status, _) = call(&app, Some(cookie), "POST", uri, Some(token.clone())).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri} works once");
    }

    let (_, mine) = call(&app, Some(&riley), "GET", LIST, None).await;
    assert_eq!(mine["accounts"][0]["external_id"], "42");
    let named = json!({ "plugin_key": PLUGIN, "external_id": "42" });
    let (status, _) = call(&app, Some(&sam), "POST", &remove, Some(named.clone())).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "only their own links");
    let (status, _) = call(&app, Some(&riley), "POST", &remove, Some(named)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        library.linked_patron(PLUGIN, "42").await.expect("read"),
        None
    );
}

#[tokio::test]
async fn a_patron_sees_what_plugins_changed_for_them() {
    let (_state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let riley = patron(&library, "riley-ext").await;
    let sam = patron(&library, "sam-ext").await;
    let link = library
        .new_patron_link(PLUGIN, "42", "@riley")
        .await
        .expect("a link");
    let token = json!({ "token": link.token.expose() });
    let confirm = format!("{LIST}/confirm");
    call(&app, Some(&riley), "POST", &confirm, Some(token)).await;
    let patron = library
        .linked_patron(PLUGIN, "42")
        .await
        .expect("read")
        .expect("linked");
    library
        .change_patron_activity(
            PLUGIN,
            &ActivityEdit {
                patron_id: patron.to_string(),
                change: ActivityChange::AddWish(WishAdd {
                    book: BookRef {
                        asin: Some("B0WISHED01".into()),
                        ..BookRef::default()
                    },
                    title: Some("Wished Book".into()),
                    authors: None,
                }),
            },
        )
        .await
        .expect("wished");
    let (_, mine) = call(&app, Some(&riley), "GET", LIST, None).await;
    assert_eq!(mine["changes"][0]["kind"], "add_wish", "{mine}");
    assert_eq!(mine["changes"][0]["title"], "Wished Book");
    let (_, theirs) = call(&app, Some(&sam), "GET", LIST, None).await;
    assert_eq!(theirs, json!({ "accounts": [], "changes": [] }));
}

#[tokio::test]
async fn an_operator_has_no_connected_services() {
    let (_state, app, _library) = crate::auth::tests::phase2_harness(TOKEN).await;
    for (method, uri, body) in [
        ("GET", LIST.to_owned(), None),
        (
            "POST",
            format!("{LIST}/pending"),
            Some(json!({ "token": "t" })),
        ),
        (
            "POST",
            format!("{LIST}/confirm"),
            Some(json!({ "token": "t" })),
        ),
        (
            "POST",
            format!("{LIST}/remove"),
            Some(json!({ "plugin_key": PLUGIN, "external_id": "42" })),
        ),
    ] {
        let (status, _) = call(&app, None, method, &uri, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{method} {uri}");
    }
}

/// A link outlives the session that confirms it, so an operator acting as a
/// patron cannot link an account of their own to them.
#[tokio::test]
async fn an_operator_acting_as_a_patron_links_nothing() {
    let (state, app, library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let riley = library
        .upsert_portal_identity("test", "riley-ext", Some("Riley"))
        .await
        .expect("a patron")
        .user_id
        .expect("a user");
    let operator = crate::auth::operator_session_cookie(&state).await;
    let acts = json!({ "user_id": riley });
    let (status, _) = call(
        &app,
        Some(&operator),
        "POST",
        "/api/auth/impersonate",
        Some(acts),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let link = library
        .new_patron_link(PLUGIN, "42", "@operator")
        .await
        .expect("a link");
    let (status, refused) = call(
        &app,
        Some(&operator),
        "POST",
        &format!("{LIST}/confirm"),
        Some(json!({ "token": link.token.expose() })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(
        library.linked_patron(PLUGIN, "42").await.expect("read"),
        None
    );
}
