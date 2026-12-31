//! Tests of the patron scope routes, driven through the router.

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use tower::ServiceExt;

use crate::auth::tests::{phase2_harness, portal_cookie_for};

/// Sends `method uri` with `cookie` and an optional JSON body; returns the
/// status and decoded body.
async fn send(
    app: &axum::Router,
    method: &str,
    uri: &str,
    cookie: &str,
    body: Option<&str>,
) -> (StatusCode, serde_json::Value) {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::COOKIE, cookie);
    if body.is_some() {
        request = request.header(header::CONTENT_TYPE, "application/json");
    }
    let response = app
        .clone()
        .oneshot(
            request
                .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
                .expect("request"),
        )
        .await
        .expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null),
    )
}

#[tokio::test]
async fn an_administrator_sets_the_default_and_a_patrons_own_scope() {
    let (_state, app, library) = phase2_harness("op-token-scopes").await;
    let admin = portal_cookie_for(&library, "test", "administrator-ext").await;
    let member_cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let member = library
        .get_portal_identity("test", "member-ext")
        .await
        .expect("read")
        .and_then(|identity| identity.user_id)
        .expect("member user");
    let administrator = library
        .get_portal_identity("test", "administrator-ext")
        .await
        .expect("read")
        .and_then(|identity| identity.user_id)
        .expect("administrator user");

    // Out of the box: the default has no rules and the member follows it.
    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/users/{member}/scope"),
        &admin,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["scope"]["rules"], serde_json::json!([]));
    assert_eq!(body["own"], false);
    assert_eq!(body["applies"], true);
    let following = body["version"].as_str().expect("version").to_owned();

    let (_, body) = send(&app, "GET", "/api/users/default-scope", &admin, None).await;
    let unrestricted = body["version"].as_str().expect("version").to_owned();
    let kids = format!(
        r#"{{"expected_version":"{unrestricted}","scope":{{"rules":[{{"field":"genre","value":" Kids ","effect":"include"}}]}}}}"#
    );
    let (status, body) = send(&app, "PUT", "/api/users/default-scope", &admin, Some(&kids)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["scope"]["rules"][0]["value"], "Kids", "trimmed");
    assert_ne!(body["version"], unrestricted.as_str(), "{body}");
    let (_, body) = send(&app, "GET", "/api/users/default-scope", &admin, None).await;
    assert_eq!(body["scope"]["rules"][0]["field"], "genre");
    // A second write from the same reading is refused.
    let (status, body) = send(&app, "PUT", "/api/users/default-scope", &admin, Some(&kids)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (_, body) = send(
        &app,
        "GET",
        &format!("/api/users/{member}/scope"),
        &admin,
        None,
    )
    .await;
    assert_eq!(
        body["scope"]["rules"][0]["value"], "Kids",
        "follows default"
    );
    assert_eq!(body["own"], false);
    assert_eq!(body["version"], following.as_str(), "not the default's");

    // The member's own scope, then back to the default.
    let own = format!(
        r#"{{"expected_version":"{following}","scope":{{"rules":[{{"field":"series","value":"Discworld","effect":"exclude"}}]}}}}"#
    );
    let (status, body) = send(
        &app,
        "PUT",
        &format!("/api/users/{member}/scope"),
        &admin,
        Some(&own),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["own"], true);
    assert_eq!(body["scope"]["rules"][0]["effect"], "exclude");
    let owned = body["version"].as_str().expect("version").to_owned();
    // Another Administrator who read the member before that write is
    // refused rather than replacing it.
    let (status, body) = send(
        &app,
        "PUT",
        &format!("/api/users/{member}/scope"),
        &admin,
        Some(&format!(
            r#"{{"expected_version":"{following}","scope":null}}"#
        )),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let (status, body) = send(
        &app,
        "PUT",
        &format!("/api/users/{member}/scope"),
        &admin,
        Some(&format!(r#"{{"expected_version":"{owned}","scope":null}}"#)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["own"], false);
    // A body without a version is refused.
    let (status, _) = send(
        &app,
        "PUT",
        &format!("/api/users/{member}/scope"),
        &admin,
        Some(r#"{"scope":null}"#),
    )
    .await;
    assert!(status.is_client_error(), "no version: {status}");

    // Bad scopes, unknown users and self-service are refused.
    let (status, body) = send(
        &app,
        "PUT",
        &format!("/api/users/{member}/scope"),
        &admin,
        Some(&format!(
            r#"{{"expected_version":"{following}","scope":{{"rules":[{{"field":"genre","value":"  ","effect":"include"}}]}}}}"#
        )),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
    assert_eq!(
        body["error"],
        "invalid patron scope: a scope rule needs a value"
    );
    let (status, _) = send(
        &app,
        "PUT",
        &format!("/api/users/{member}/scope"),
        &admin,
        Some(&format!(
            r#"{{"expected_version":"{following}","scope":{{"rules":[{{"field":"shelf","value":"x","effect":"include"}}]}}}}"#
        )),
    )
    .await;
    assert!(status.is_client_error(), "unknown field: {status}");
    let (status, _) = send(&app, "GET", "/api/users/99999/scope", &admin, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, body) = send(
        &app,
        "PUT",
        &format!("/api/users/{administrator}/scope"),
        &admin,
        Some(&format!(
            r#"{{"expected_version":"{following}","scope":null}}"#
        )),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "own scope: {body}");

    // A member may neither read nor change scopes.
    let (status, _) = send(
        &app,
        "GET",
        &format!("/api/users/{member}/scope"),
        &member_cookie,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(
        &app,
        "PUT",
        "/api/users/default-scope",
        &member_cookie,
        Some(&format!(
            r#"{{"expected_version":"{unrestricted}","scope":{{}}}}"#
        )),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // An Owner or Administrator is never scoped.
    let owner = library
        .get_portal_identity("test", "admin-ext")
        .await
        .expect("read")
        .and_then(|identity| identity.user_id)
        .expect("owner user");
    let owner_cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let (_, body) = send(
        &app,
        "GET",
        &format!("/api/users/{owner}/scope"),
        &owner_cookie,
        None,
    )
    .await;
    assert_eq!(body["applies"], false, "{body}");

    let audited = library
        .list_security_audit_events(50)
        .await
        .expect("audit")
        .into_iter()
        .map(|event| event.action)
        .collect::<Vec<_>>();
    assert!(audited.iter().any(|e| e == "patron_scope_default"));
    assert!(audited.iter().any(|e| e == "user_patron_scope"));
}

#[tokio::test]
async fn an_administrator_sets_the_default_and_a_patrons_own_controls() {
    let (_state, app, library) = phase2_harness("op-token-controls").await;
    let admin = portal_cookie_for(&library, "test", "administrator-ext").await;
    let member_cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let user_of = |external: &'static str| {
        let library = library.clone();
        async move {
            library
                .get_portal_identity("test", external)
                .await
                .expect("read")
                .and_then(|identity| identity.user_id)
                .expect("user")
        }
    };
    let member = user_of("member-ext").await;
    let administrator = user_of("administrator-ext").await;

    // Out of the box every control is on and nothing is overridden.
    let (status, body) = send(
        &app,
        "GET",
        &format!("/api/users/{member}/controls"),
        &admin,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["overrides"], serde_json::json!({}));
    assert_eq!(body["effective"]["download"], true);
    assert_eq!(body["applies"], true);
    assert_eq!(body["follows_default"], true);

    // The default turns prices off; the member follows it.
    let (status, body) = send(
        &app,
        "PATCH",
        "/api/users/default-controls",
        &admin,
        Some(r#"{"changes":{"see_prices":false}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["controls"]["see_prices"], false);
    assert_eq!(body["controls"]["download"], true);
    // Another Administrator changing another control keeps that change.
    let (status, body) = send(
        &app,
        "PATCH",
        "/api/users/default-controls",
        &admin,
        Some(r#"{"changes":{"upload":true}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["controls"]["upload"], true);
    assert_eq!(body["controls"]["see_prices"], false, "kept");
    let (_, body) = send(&app, "GET", "/api/users/default-controls", &admin, None).await;
    assert_eq!(body["controls"]["see_prices"], false);

    // The member alone loses account linking and keeps prices.
    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/api/users/{member}/controls"),
        &admin,
        Some(r#"{"changes":{"link_accounts":"off"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/api/users/{member}/controls"),
        &admin,
        Some(r#"{"changes":{"see_prices":"on"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["overrides"]["link_accounts"], false);
    assert_eq!(body["effective"]["link_accounts"], false);
    assert_eq!(body["effective"]["see_prices"], true);
    assert_eq!(body["defaults"]["see_prices"], false);
    assert!(
        !bookclerk_control_plane::member_may_connect_accounts(&library, member)
            .await
            .unwrap()
    );
    let (_, users) = send(&app, "GET", "/api/users", &admin, None).await;
    let row = users["users"]
        .as_array()
        .expect("users")
        .iter()
        .find(|row| row["id"] == member)
        .expect("member row")
        .clone();
    assert_eq!(row["controls"]["link_accounts"], false, "{row}");
    assert!(library
        .list_security_audit_events(20)
        .await
        .unwrap()
        .iter()
        .any(|event| event.action == "user_member_controls"));

    // An unknown control is refused, and so is setting one's own.
    let (status, _) = send(
        &app,
        "PATCH",
        &format!("/api/users/{member}/controls"),
        &admin,
        Some(r#"{"changes":{"fly":"off"}}"#),
    )
    .await;
    assert!(status.is_client_error(), "{status}");
    let (status, _) = send(
        &app,
        "PATCH",
        &format!("/api/users/{administrator}/controls"),
        &admin,
        Some(r#"{"changes":{}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // An Owner limits an Administrator; the patrons' default does not.
    let owner = portal_cookie_for(&library, "test", "admin-ext").await;
    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/api/users/{administrator}/controls"),
        &owner,
        Some(r#"{"changes":{"link_accounts":"off"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["applies"], true);
    assert_eq!(body["follows_default"], false);
    assert_eq!(body["effective"]["link_accounts"], false);
    assert_eq!(body["effective"]["see_prices"], true, "not the default");
    assert!(
        !bookclerk_control_plane::member_may_connect_accounts(&library, administrator)
            .await
            .unwrap()
    );

    // A member may neither read nor write controls.
    let (status, _) = send(
        &app,
        "GET",
        "/api/users/default-controls",
        &member_cookie,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = send(
        &app,
        "PATCH",
        "/api/users/default-controls",
        &member_cookie,
        Some(r#"{"changes":{}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Back to the default for every control.
    let (status, body) = send(
        &app,
        "PATCH",
        &format!("/api/users/{member}/controls"),
        &admin,
        Some(r#"{"changes":{"link_accounts":"default","see_prices":"default"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["overrides"], serde_json::json!({}));
    assert_eq!(body["effective"]["see_prices"], false);
}

#[tokio::test]
async fn a_patron_without_requests_is_refused_before_the_ask_is_read() {
    let (_state, app, library) = phase2_harness("op-token-requests").await;
    let member_cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let member = library
        .get_portal_identity("test", "member-ext")
        .await
        .expect("read")
        .and_then(|identity| identity.user_id)
        .expect("member user");
    let ask = r#"{"work_id":"0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b"}"#;
    // Allowed: the ask reaches the library, which has no branch listing it.
    let (status, _) = send(
        &app,
        "POST",
        "/api/branch-requests",
        &member_cookie,
        Some(ask),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    bookclerk_control_plane::set_member_control_overrides(
        &library,
        member,
        bookclerk_control_plane::ControlOverrides {
            request_books: Some(false),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let (status, _) = send(
        &app,
        "POST",
        "/api/branch-requests",
        &member_cookie,
        Some(ask),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_caller_check_follows_the_callers_controls() {
    use bookclerk_control_plane::{set_member_control_overrides, ControlOverrides, MemberControl};
    let (state, _app, library) = phase2_harness("op-token-caller-may").await;
    let member_cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let member = library
        .get_portal_identity("test", "member-ext")
        .await
        .expect("read")
        .and_then(|identity| identity.user_id)
        .expect("member user");
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        header::COOKIE,
        member_cookie.parse().expect("cookie header"),
    );
    assert!(super::caller_may(&state, &headers, MemberControl::SeePrices).await);
    set_member_control_overrides(
        &library,
        member,
        ControlOverrides {
            see_prices: Some(false),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(!super::caller_may(&state, &headers, MemberControl::SeePrices).await);
    assert!(super::caller_may(&state, &headers, MemberControl::Download).await);
    // The operator token is never limited.
    let mut operator = axum::http::HeaderMap::new();
    operator.insert(
        header::AUTHORIZATION,
        "Bearer op-token-caller-may".parse().expect("bearer header"),
    );
    assert!(super::caller_may(&state, &operator, MemberControl::SeePrices).await);
}

#[tokio::test]
async fn a_discover_answer_names_what_the_patron_may_see() {
    let (_state, app, library) = phase2_harness("op-token-feed-visibility").await;
    let admin = portal_cookie_for(&library, "test", "administrator-ext").await;
    let member_cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let member = library
        .get_portal_identity("test", "member-ext")
        .await
        .expect("read")
        .and_then(|identity| identity.user_id)
        .expect("member user");
    let seen = |cookie: &str| {
        let (app, cookie) = (app.clone(), cookie.to_string());
        async move {
            let (status, body) =
                send(&app, "GET", "/api/discover/recommendations", &cookie, None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            body["visibility"].as_str().map(str::to_owned)
        }
    };
    // Nothing to recommend from yet, so nothing to replace.
    assert_eq!(seen(&member_cookie).await, None);
    let wish = r#"{"title":"The Left Hand of Darkness","isbn":"9780441478125"}"#;
    let (status, body) = send(&app, "POST", "/api/wishlist", &member_cookie, Some(wish)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let everything = seen(&member_cookie).await.expect("visibility");
    assert_eq!(everything, "all:prices");

    // Each change to the scope is another visibility for the patron it
    // applies to, and none for an administrator, who has no scope.
    let mut named = vec![everything];
    for genre in ["Horror", "Erotica"] {
        let uri = format!("/api/users/{member}/scope");
        let (_, body) = send(&app, "GET", &uri, &admin, None).await;
        let version = body["version"].as_str().expect("version");
        let scope = format!(
            r#"{{"expected_version":"{version}","scope":{{"rules":[{{"field":"genre","value":"{genre}","effect":"exclude"}}]}}}}"#
        );
        let (status, body) = send(&app, "PUT", &uri, &admin, Some(&scope)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let now = seen(&member_cookie).await.expect("visibility");
        assert!(
            now.starts_with("scope-") && !named.contains(&now),
            "{named:?} {now}"
        );
        assert_eq!(seen(&member_cookie).await.as_ref(), Some(&now), "settled");
        named.push(now);
    }
    assert_eq!(seen(&admin).await.as_deref(), Some("all:prices"));

    // So is losing sight of prices.
    bookclerk_control_plane::set_member_control_overrides(
        &library,
        member,
        bookclerk_control_plane::ControlOverrides {
            see_prices: Some(false),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let unpriced = seen(&member_cookie).await.expect("visibility");
    assert!(unpriced.ends_with(":no-prices"), "{unpriced}");
}

#[tokio::test]
async fn discover_answers_drop_prices_for_a_patron_who_may_not_see_them() {
    let (_state, app, library) = phase2_harness("op-token-hide-prices").await;
    let member_cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let query = r#"{"title":"The Left Hand of Darkness","isbn":"9780441478125"}"#;
    // While the patron may see prices they get the history of each store, and no
    // store is configured here.
    let (status, body) = send(
        &app,
        "POST",
        "/api/discover/price-history",
        &member_cookie,
        Some(query),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, serde_json::json!({ "stores": [] }));
    let member = library
        .get_portal_identity("test", "member-ext")
        .await
        .expect("read")
        .and_then(|identity| identity.user_id)
        .expect("member user");
    bookclerk_control_plane::set_member_control_overrides(
        &library,
        member,
        bookclerk_control_plane::ControlOverrides {
            see_prices: Some(false),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    // The session check tells the app, so it builds no store links either.
    let (status, me) = send(&app, "GET", "/api/auth/me", &member_cookie, None).await;
    assert_eq!(status, StatusCode::OK, "{me}");
    assert_eq!(me["see_prices"], false, "{me}");
    let (status, body) = send(
        &app,
        "POST",
        "/api/discover/purchase-hints",
        &member_cookie,
        Some(query),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // No store is configured here, so the answer carries no hint to strip;
    // the redaction itself is checked on each answer type in
    // bookclerk-discover and on the wishlist row below.
    assert!(body["best"].is_null(), "{body}");
    let (status, body) = send(
        &app,
        "POST",
        "/api/discover/price-history",
        &member_cookie,
        Some(query),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body, serde_json::json!({ "stores": [] }));
    let (status, _) = send(
        &app,
        "POST",
        "/api/discover/price-history",
        &member_cookie,
        Some(r#"{"title":" "}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let (status, body) = send(
        &app,
        "POST",
        "/api/discover/purchase-hints/batch",
        &member_cookie,
        Some(&format!(r#"{{"queries":[{query}]}}"#)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send(
        &app,
        "GET",
        "/api/discover/search?q=darkness",
        &member_cookie,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = send(
        &app,
        "GET",
        "/api/discover/recommendations",
        &member_cookie,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // The wishlist routes drop them too: create, list and remove a wish.
    let (status, wish) = send(&app, "POST", "/api/wishlist", &member_cookie, Some(query)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{wish}");
    let (status, body) = send(&app, "GET", "/api/wishlist", &member_cookie, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body.as_array().map(Vec::len), Some(1), "{body}");
    let uuid = wish["uuid"].as_str().expect("wish uuid");
    let (status, body) = send(
        &app,
        "DELETE",
        &format!("/api/wishlist/{uuid}"),
        &member_cookie,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn a_patron_sets_the_price_their_own_wish_waits_for() {
    let (_state, app, library) = phase2_harness("op-token-target-price").await;
    let member_cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let admin = portal_cookie_for(&library, "test", "administrator-ext").await;
    let wish = r#"{"title":"The Left Hand of Darkness","isbn":"9780441478125"}"#;
    let (status, wish) = send(&app, "POST", "/api/wishlist", &member_cookie, Some(wish)).await;
    assert_eq!(status, StatusCode::ACCEPTED, "{wish}");
    let uuid = wish["uuid"].as_str().expect("wish uuid");
    let path = format!("/api/wishlist/{uuid}/target-price");
    let price = r#"{"price_cents":500,"currency":"USD"}"#;
    let waits_for = || async {
        let (status, body) = send(&app, "GET", "/api/wishlist", &member_cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body[0]["target_price"].clone()
    };
    assert!(waits_for().await.is_null());
    for (cookie, body, wanted) in [
        (&admin, price, StatusCode::FORBIDDEN),
        (
            &member_cookie,
            r#"{"price_cents":-1,"currency":"USD"}"#,
            StatusCode::BAD_REQUEST,
        ),
        (
            &member_cookie,
            r#"{"price_cents":500,"currency":"usd"}"#,
            StatusCode::BAD_REQUEST,
        ),
        (&member_cookie, r#"[500,"USD"]"#, StatusCode::BAD_REQUEST),
        (
            &member_cookie,
            r#"{"price_cents":1,"price_cents":500,"currency":"USD"}"#,
            StatusCode::BAD_REQUEST,
        ),
        (&member_cookie, price, StatusCode::NO_CONTENT),
    ] {
        let (status, answer) = send(&app, "PUT", &path, cookie, Some(body)).await;
        assert_eq!(status, wanted, "{body}: {answer}");
    }
    assert_eq!(
        waits_for().await,
        serde_json::json!({ "price_cents": 500, "currency": "USD" })
    );
    let (status, _) = send(&app, "DELETE", &path, &member_cookie, None).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(waits_for().await.is_null());

    // Nobody waits for a price they may not see, or on a wish that is gone.
    let member = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .and_then(|identity| identity.user_id)
        .expect("the member");
    let see_prices = |see: bool| {
        let (library, member) = (library.clone(), member);
        async move {
            bookclerk_control_plane::set_member_control_overrides(
                &library,
                member,
                bookclerk_control_plane::ControlOverrides {
                    see_prices: Some(see),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        }
    };
    see_prices(false).await;
    let (status, _) = send(&app, "PUT", &path, &member_cookie, Some(price)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    see_prices(true).await;
    let gone = "/api/wishlist/0b7e4c1d-2a3f-4e5d-9c8b-7a6f5e4d3c2b/target-price";
    let (status, _) = send(&app, "PUT", gone, &member_cookie, Some(price)).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let removed = format!("/api/wishlist/{uuid}");
    let (status, _) = send(&app, "DELETE", &removed, &member_cookie, None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = send(&app, "PUT", &path, &member_cookie, Some(price)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // The operator has no inbox to be told in.
    let own = library
        .create_title_request(&bookclerk_library::NewTitleRequest {
            uuid: None,
            identity_id: None,
            title: "The Dispossessed".into(),
            authors: None,
            asin: None,
            isbn: None,
            notes: None,
            status: bookclerk_library::RequestStatus::Open,
            resolved_edition_id: None,
            cover_url: None,
        })
        .await
        .unwrap();
    let request = Request::builder()
        .method("PUT")
        .uri(format!("/api/wishlist/{}/target-price", own.uuid))
        .header(header::AUTHORIZATION, "Bearer op-token-target-price")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(price))
        .expect("request");
    let answer = app.clone().oneshot(request).await.expect("response");
    assert_eq!(answer.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_wish_shows_its_book_once_the_library_holds_what_the_patron_may_see() {
    let (_state, app, library) = phase2_harness("op-token-wished-works").await;
    let member_cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let admin = portal_cookie_for(&library, "test", "administrator-ext").await;
    library
        .upsert_account("audible", "acct", "us", None, true, "audible")
        .await
        .unwrap();
    library
        .upsert_book(&bookclerk_library::NewBook::minimal(
            "B0EMMA0001",
            "acct",
            "us",
            "Emma",
        ))
        .await
        .unwrap();
    for body in [
        r#"{"title":"Emma","asin":"B0EMMA0001"}"#,
        r#"{"title":"Persuasion","asin":"B0PERSUA01"}"#,
    ] {
        let (status, wish) = send(&app, "POST", "/api/wishlist", &member_cookie, Some(body)).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{wish}");
    }
    let list = || async {
        let (status, body) = send(&app, "GET", "/api/wishlist", &member_cookie, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let of = |title: &str| {
            body.as_array()
                .unwrap()
                .iter()
                .find(|wish| wish["title"] == title)
                .unwrap_or_else(|| panic!("no {title}: {body}"))
                .clone()
        };
        (of("Emma"), of("Persuasion"))
    };

    // The Library's list is an index a job keeps; no job runs here.
    let (emma, _) = list().await;
    let work = emma["work_id"].as_str().unwrap().to_string();
    library
        .refresh_library_works(std::slice::from_ref(&work))
        .await
        .unwrap();
    let (emma, persuasion) = list().await;
    assert_eq!(
        emma["arrival"],
        serde_json::json!({"acquire_status": "not_acquired", "is_started": false}),
        "{emma}"
    );
    assert!(persuasion.get("arrival").is_none(), "{persuasion}");

    library
        .set_acquire_status(
            "B0EMMA0001",
            "acct",
            bookclerk_library::AcquireStatus::Acquired,
            Some("emma.m4b"),
            None,
        )
        .await
        .unwrap();
    library.refresh_library_works(&[work]).await.unwrap();
    let (emma, _) = list().await;
    assert_eq!(emma["arrival"]["acquire_status"], "acquired", "{emma}");
    let editions = library.acquire_titles_named(None, "B0EMMA0001").await;
    assert_eq!(
        emma["arrival"]["play_edition_id"],
        editions.unwrap()[0].edition_id.as_str(),
        "{emma}"
    );

    // A patron whose scope hides the book sees only their own wish.
    let (_, scope) = send(&app, "GET", "/api/users/default-scope", &admin, None).await;
    let kids = format!(
        r#"{{"expected_version":{},"scope":{{"rules":[{{"field":"genre","value":"Kids","effect":"include"}}]}}}}"#,
        scope["version"]
    );
    let (status, body) = send(&app, "PUT", "/api/users/default-scope", &admin, Some(&kids)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (emma, _) = list().await;
    assert!(emma.get("arrival").is_none(), "{emma}");
}

#[tokio::test]
async fn a_title_meta_batch_answers_one_incomplete_flag_per_query() {
    let (_state, app, library) = phase2_harness("op-token-title-meta-batch").await;
    let member_cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let (status, body) = send(
        &app,
        "POST",
        "/api/discover/title-meta/batch",
        &member_cookie,
        Some(r#"{"queries":[]}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["results"], serde_json::json!([]), "{body}");
    assert_eq!(body["incomplete"], serde_json::json!([]), "{body}");
}

#[test]
fn a_wishlist_row_keeps_its_stores_and_loses_prices_and_links() {
    let mut row: bookclerk_library::TitleRequestRecord =
        serde_json::from_value(serde_json::json!({
            "id": 1,
            "uuid": "0b7e4c1d-2a3f-4e5d-9c8b-7a6f5e4d3c2b",
            "title": "The Left Hand of Darkness",
            "status": "open",
            "work_key": "isbn:9780441478125",
            "work_id": "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b",
            "sources": [{
                "id": 1,
                "title_request_id": 1,
                "source": "libro",
                "product_id": "9780441478125",
                "title": "The Left Hand of Darkness",
                "cover_url": "https://covers.example/lhod.jpg",
                "created_at": "2026-10-29T10:12:00Z",
                "updated_at": "2026-10-29T10:12:00Z",
                "url": "https://libro.fm/audiobooks/9780441478125",
                "price_cents": 1499,
                "currency": "USD",
                "price_label": "$14.99"
            }],
            "purchase_hints": [{
                "source": "libro",
                "product_id": "9780441478125",
                "url": "https://libro.fm/audiobooks/9780441478125",
                "price_cents": 1499,
                "currency": "USD",
                "price_label": "$14.99",
                "list_price_cents": 2999,
                "list_price_label": "$29.99",
                "member_price_cents": 1499,
                "member_price_label": "$14.99"
            }],
            "created_at": "2026-10-29T10:12:00Z",
            "updated_at": "2026-10-29T10:12:00Z"
        }))
        .expect("wishlist row");
    row.hide_prices_and_links();
    let hint = serde_json::to_value(&row.purchase_hints[0]).expect("hint");
    assert_eq!(
        hint,
        serde_json::json!({"source": "libro", "product_id": "9780441478125"})
    );
    let source = &row.sources[0];
    assert_eq!(source.url, None);
    assert_eq!(source.price_cents, None);
    assert_eq!(source.currency, None);
    assert_eq!(source.price_label, None);
    assert_eq!(source.title.as_deref(), Some("The Left Hand of Darkness"));
    assert!(source.cover_url.is_some(), "the cover stays");
}

#[tokio::test]
async fn the_operator_sets_the_default_controls_and_a_stale_session_may_not() {
    use bookclerk_control_plane::MemberControl;
    let (state, app, _library) = phase2_harness("op-token-default-controls").await;
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri("/api/users/default-controls")
                .header(header::AUTHORIZATION, "Bearer op-token-default-controls")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"changes":{"upload":false}}"#))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    // A cookie for no session is refused rather than given the default.
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        header::COOKIE,
        "bookclerk_portal_session=not-a-session"
            .parse()
            .expect("cookie header"),
    );
    assert!(!super::caller_may(&state, &headers, MemberControl::Download).await);
}
