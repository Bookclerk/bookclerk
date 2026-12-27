//! Clerk sign-in, library side: the consent API, the `/oidc/authorize`
//! hand-off, the token redeem and its refusals, and where the session
//! token is accepted once issued.

use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::routing::{get, post};
use bookclerk_library::{hash_token, PortalSessionKind, UserRole};
use bookclerk_node_proto::{
    pkce_challenge, ClerkScope, BRANCH_CLIENT_ID, CLERK_CLIENT_ID, CLERK_SCOPE, CLERK_TOKEN_LEN,
    PERSON_SYNC_SCOPE,
};
use http_body_util::BodyExt as _;
use serde_json::{json, Value};
use tower::ServiceExt as _;

use super::super::branch::tests::{call, LOOPBACK};
use crate::api::AppState;
use crate::auth::UserCaller;

/// Where the clerk wants the code.
const REDIRECT: &str = "http://127.0.0.1:41923/clerk/callback";

/// A LAN peer over plain HTTP.
const LAN: (&str, &str) = ("192.168.1.20:5000", "0.0.0.0:8787");

/// The clerk sign-in routes as the daemon mounts them, for `caller` seen
/// from `peer` on a listener bound to `local`.
fn routes(state: &Arc<AppState>, caller: UserCaller, (peer, local): (&str, &str)) -> axum::Router {
    let peer: std::net::SocketAddr = peer.parse().unwrap();
    let local: std::net::SocketAddr = local.parse().unwrap();
    axum::Router::new()
        .route("/api/clerk/v1/token", post(super::post_clerk_token))
        .route(
            "/api/auth/clerk-consent",
            get(super::get_clerk_consent).post(super::post_clerk_consent),
        )
        .layer(axum::Extension(caller))
        .layer(axum::Extension(super::super::transport::LocalAddr(local)))
        .layer(axum::extract::connect_info::MockConnectInfo(peer))
        .with_state(Arc::clone(state))
}

/// A PKCE verifier (43+ unreserved characters).
fn verifier(tag: char) -> String {
    std::iter::repeat_n(tag, 48).collect()
}

/// The authorization request for `verifier`, as the consent page relays it.
fn params(verifier: &str) -> Value {
    json!({
        "client_id": CLERK_CLIENT_ID,
        "redirect_uri": REDIRECT,
        "response_type": "code",
        "scope": CLERK_SCOPE,
        "state": "state-1",
        "code_challenge": pkce_challenge(verifier),
        "code_challenge_method": "S256",
        "clerk_name": "Riley's laptop",
    })
}

/// A request as a query string.
fn query(params: &Value) -> String {
    let mut out = url::form_urlencoded::Serializer::new(String::new());
    for (name, value) in params.as_object().unwrap() {
        out.append_pair(name, value.as_str().unwrap());
    }
    out.finish()
}

/// Approves the request for `verifier` as `app`'s user; answers the code.
async fn approve(app: &axum::Router, verifier: &str) -> String {
    let mut body = params(verifier);
    body["approve"] = json!(true);
    let (status, headers, answer) = call(app, "POST", "/api/auth/clerk-consent", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    let redirect = url::Url::parse(answer["redirect"].as_str().unwrap()).unwrap();
    assert!(redirect.as_str().starts_with(REDIRECT), "{redirect}");
    let pairs: std::collections::HashMap<_, _> = redirect.query_pairs().into_owned().collect();
    assert_eq!(pairs["state"], "state-1");
    pairs["code"].clone()
}

/// The token body for `code`.
fn redeem(code: &str, verifier: &str) -> Value {
    json!({ "code": code, "code_verifier": verifier, "redirect_uri": REDIRECT })
}

/// A library with one active member.
async fn library(
    files: &tempfile::TempDir,
) -> (Arc<AppState>, bookclerk_library::LibraryStore, i64) {
    let (state, store) = super::super::tests::test_state(files).await;
    let member = store
        .create_user(UserRole::Member, Some("Riley"), None)
        .await
        .unwrap();
    (state, store, member.id)
}

#[tokio::test]
async fn a_consented_code_redeems_once_for_a_labelled_clerk_session() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store, member) = library(&files).await;
    let app = routes(&state, UserCaller::User { user_id: member }, LOOPBACK);

    let (status, _, page) = call(
        &app,
        "GET",
        &format!("/api/auth/clerk-consent?{}", query(&params(&verifier('a')))),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["clerk_name"], "Riley's laptop");
    assert_eq!(page["library_name"], "localhost");
    assert_eq!(page["redirect_origin"], "http://127.0.0.1:41923");
    assert_eq!(page["user"]["id"], member);

    let verifier = verifier('b');
    let code = approve(&app, &verifier).await;
    let (status, _, answer) = call(
        &app,
        "POST",
        "/api/clerk/v1/token",
        Some(redeem(&code, &verifier)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let token = answer["token"].as_str().unwrap();
    assert_eq!(token.len(), CLERK_TOKEN_LEN);
    assert_eq!(answer["user"]["id"], member);
    assert_eq!(answer["user"]["display_name"], "Riley");
    assert_eq!(answer["idle_secs"], 90 * 24 * 3600);
    let library = bookclerk_control_plane::load_library_row(&store)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(answer["library_id"], library.library_id);

    // The session is a clerk session, labelled with the consented name,
    // and resolves only as one.
    let identity = store
        .get_clerk_session_identity(&hash_token(token), chrono::Duration::days(90))
        .await
        .unwrap()
        .expect("a clerk session");
    assert_eq!(identity.user_id, Some(member));
    assert!(store
        .get_portal_session_identity(&hash_token(token))
        .await
        .unwrap()
        .is_none());
    let rows = store
        .list_portal_session_records_for_identity(identity.id)
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].kind, PortalSessionKind::Clerk);
    assert_eq!(rows[0].client_label.as_deref(), Some("Riley's laptop"));

    // A code redeems once.
    let (status, _, refused) = call(
        &app,
        "POST",
        "/api/clerk/v1/token",
        Some(redeem(&code, &verifier)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "sign_in_refused");
}

#[tokio::test]
async fn a_mismatched_exchange_spends_the_code() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, _store, member) = library(&files).await;
    let app = routes(&state, UserCaller::User { user_id: member }, LOOPBACK);

    let good = verifier('c');
    let code = approve(&app, &good).await;
    let (status, _, refused) = call(
        &app,
        "POST",
        "/api/clerk/v1/token",
        Some(redeem(&code, &verifier('d'))),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "sign_in_refused");
    let (status, _, _) = call(
        &app,
        "POST",
        "/api/clerk/v1/token",
        Some(redeem(&code, &good)),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "a refused exchange spends the code"
    );

    let code = approve(&app, &good).await;
    let mut wrong_redirect = redeem(&code, &good);
    wrong_redirect["redirect_uri"] = json!("http://127.0.0.1:41923/elsewhere");
    let (status, _, _) = call(&app, "POST", "/api/clerk/v1/token", Some(wrong_redirect)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (status, _, _) = call(&app, "POST", "/api/clerk/v1/token", Some(redeem("", &good))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, refused) = call(
        &app,
        "POST",
        "/api/clerk/v1/token",
        Some(json!({"code": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{refused}");
}

#[tokio::test]
async fn another_oauth_clients_code_never_redeems_here() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store, member) = library(&files).await;
    let app = routes(&state, UserCaller::User { user_id: member }, LOOPBACK);

    let verifier = verifier('e');
    let code = "branch-code-that-is-long-enough-to-look-real";
    store
        .insert_oidc_auth_code(
            &hash_token(code),
            bookclerk_library::OidcAuthCode {
                client_id: BRANCH_CLIENT_ID.into(),
                user_id: member,
                redirect_uri: REDIRECT.into(),
                code_challenge: pkce_challenge(&verifier),
                code_challenge_method: "S256".into(),
                scope: CLERK_SCOPE.into(),
                session_id: None,
            },
            bookclerk_library::OidcCodeClient::BuiltIn,
            chrono::Utc::now() + chrono::Duration::seconds(60),
        )
        .await
        .unwrap();
    let (status, _, refused) = call(
        &app,
        "POST",
        "/api/clerk/v1/token",
        Some(redeem(code, &verifier)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "sign_in_refused");
}

#[tokio::test]
async fn consent_refuses_malformed_requests_and_plain_http_from_afar() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, _store, member) = library(&files).await;
    let app = routes(&state, UserCaller::User { user_id: member }, LOOPBACK);

    let good = params(&verifier('f'));
    for (field, value, detail) in [
        ("client_id", "bookclerk-branch", "unknown client"),
        (
            "scope",
            "node:enroll",
            "scope must be library:member or person:sync",
        ),
        (
            "code_challenge_method",
            "plain",
            "an S256 code challenge is required",
        ),
        (
            "code_challenge",
            "short",
            "an S256 code challenge is required",
        ),
        (
            "redirect_uri",
            "http://192.168.1.5/clerk/callback",
            "the redirect URI must be a loopback or https URL",
        ),
        (
            "clerk_name",
            "",
            "the clerk needs a name of 1 to 64 characters",
        ),
    ] {
        let mut bad = good.clone();
        bad[field] = json!(value);
        let (status, _, refused) = call(
            &app,
            "GET",
            &format!("/api/auth/clerk-consent?{}", query(&bad)),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{field}: {refused}");
        assert_eq!(refused["detail"], detail, "{field}");
    }

    // Denying never issues a code.
    let mut deny = good.clone();
    deny["approve"] = json!(false);
    let (status, _, answer) = call(&app, "POST", "/api/auth/clerk-consent", Some(deny)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let redirect = answer["redirect"].as_str().unwrap();
    assert!(redirect.contains("error=access_denied"), "{redirect}");
    assert!(!redirect.contains("code="), "{redirect}");

    // Approving from another machine over plain HTTP is refused.
    let lan = routes(&state, UserCaller::User { user_id: member }, LAN);
    let mut body = good;
    body["approve"] = json!(true);
    let (status, _, refused) = call(&lan, "POST", "/api/auth/clerk-consent", Some(body)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "transport_insecure");

    // The operator alone is not a user to sign in as.
    let operator = routes(&state, UserCaller::Operator, LOOPBACK);
    let (status, _, refused) = call(
        &operator,
        "GET",
        &format!("/api/auth/clerk-consent?{}", query(&params(&verifier('g')))),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    assert_eq!(refused["error"], "user_required");
}

#[tokio::test]
async fn authorize_hands_a_clerk_request_to_its_consent_page() {
    let (_state, app, _store) = crate::auth::tests::phase2_harness("operator-token").await;
    let q = query(&params(&verifier('h')));
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/oidc/authorize?{q}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response.headers()[header::LOCATION],
        format!("/clerk/approve?{q}").as_str()
    );

    let mut bad = params(&verifier('h'));
    bad["scope"] = json!("openid");
    let response = app
        .oneshot(
            Request::builder()
                .uri(format!("/oidc/authorize?{}", query(&bad)))
                .header(header::ACCEPT, "application/json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_token_endpoint_never_redeems_a_clerk_code() {
    let (_state, app, _store) = crate::auth::tests::phase2_harness("operator-token").await;
    let form = format!(
        "grant_type=authorization_code&code=abc&redirect_uri={}&client_id={CLERK_CLIENT_ID}&code_verifier={}",
        url::form_urlencoded::byte_serialize(REDIRECT.as_bytes()).collect::<String>(),
        verifier('i'),
    );
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/oidc/token")
                .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .header(header::ACCEPT, "application/json")
                .body(Body::from(form))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

/// The full router as a listener bound to `local` serves it, seen from
/// `peer`.
fn served(app: axum::Router, (peer, local): (&str, &str)) -> axum::Router {
    let peer: std::net::SocketAddr = peer.parse().unwrap();
    let local: std::net::SocketAddr = local.parse().unwrap();
    app.layer(axum::Extension(super::super::transport::LocalAddr(local)))
        .layer(axum::extract::connect_info::MockConnectInfo(peer))
}

/// Sends `method uri` with one extra header; answers status and body.
async fn with_header(
    app: &axum::Router,
    method: &str,
    uri: &str,
    header: (header::HeaderName, String),
) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(uri)
                .header(header.0, header.1)
                .header(header::ACCEPT, "application/json")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// A clerk session for the harness's member; answers its token.
async fn clerk_card(store: &bookclerk_library::LibraryStore) -> String {
    let identity = store
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .expect("member identity");
    let token = "Zm9vYmFyYmF6cXV4cXV1eGNvcmdlZ3JhdWx0Z2FycGx".to_owned();
    store
        .insert_clerk_session(
            &hash_token(&token),
            identity.id,
            chrono::Utc::now() + chrono::Duration::days(1),
            "Riley's laptop",
            bookclerk_node_proto::ClerkScope::Member,
        )
        .await
        .unwrap();
    token
}

#[tokio::test]
async fn a_library_card_opens_the_library_routes_and_nothing_else() {
    let (_state, app, store) = crate::auth::tests::phase2_harness("operator-token").await;
    let token = clerk_card(&store).await;
    let app = served(app, LOOPBACK);
    let card = (header::AUTHORIZATION, format!("Bookclerk-Clerk {token}"));

    let (status, body) = with_header(&app, "GET", "/api/library/works", card.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = with_header(&app, "GET", "/api/auth/sessions", card.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let sessions = body["sessions"].as_array().unwrap();
    let current: Vec<_> = sessions
        .iter()
        .filter(|s| s["is_current"] == true)
        .collect();
    assert_eq!(current.len(), 1, "{body}");
    assert_eq!(current[0]["kind"], "portal");
    assert_eq!(current[0]["channel"], "clerk");
    assert_eq!(current[0]["client_label"], "Riley's laptop");

    // Administration and routes that check a session themselves never see
    // the token.
    for (method, uri) in [
        ("GET", "/api/config/branches"),
        ("GET", "/api/config/node-invites"),
        ("GET", "/api/users"),
        ("GET", "/api/jobs"),
        ("GET", "/api/config/plugins"),
    ] {
        let (status, body) = with_header(&app, method, uri, card.clone()).await;
        assert!(
            status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN,
            "{method} {uri}: {status} {body}"
        );
    }
    let (status, body) = with_header(&app, "GET", "/api/auth/me", card.clone()).await;
    assert_ne!(body["authenticated"], true, "{status} {body}");

    // The card is never a cookie, and a browser session is never a library
    // card.
    let cookie = (
        header::COOKIE,
        format!("{}={token}", crate::auth::PORTAL_SESSION_COOKIE),
    );
    let (status, _) = with_header(&app, "GET", "/api/library/works", cookie).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let browser = crate::auth::tests::portal_cookie_for(&store, "test", "member-ext").await;
    let browser_raw = browser.split_once('=').unwrap().1.to_owned();
    let (status, _) = with_header(
        &app,
        "GET",
        "/api/library/works",
        (
            header::AUTHORIZATION,
            format!("Bookclerk-Clerk {browser_raw}"),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Plain HTTP from another machine is refused before the session is read.
    let lan = served(
        crate::auth::tests::phase2_harness("operator-token").await.1,
        LAN,
    );
    let (status, body) = with_header(&lan, "GET", "/api/library/works", card.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], "transport_insecure");
    // In the standard error body the library routes declare.
    assert_eq!(body["status"], 403);
    assert!(body["message"].is_string(), "{body}");

    // Signing out ends the session.
    let (status, _) = with_header(&app, "POST", "/api/auth/logout", card.clone()).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = with_header(&app, "GET", "/api/library/works", card).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[test]
fn the_built_in_client_id_cannot_be_registered() {
    assert!(crate::oidc::validate_client_id(CLERK_CLIENT_ID).is_err());
    assert!(crate::oidc::validate_client_id(&format!(" {CLERK_CLIENT_ID} ")).is_err());
    assert!(crate::oidc::validate_client_id("bookclerk-clerks").is_ok());
}

#[test]
fn the_stored_scope_carries_the_name_and_the_approving_identity() {
    for scope in [ClerkScope::Member, ClerkScope::PersonSync] {
        for identity_id in [None, Some(42)] {
            let stored = super::consented_scope(scope, "Riley's laptop", identity_id);
            assert_eq!(
                super::consented(&stored),
                Some(super::Consent {
                    scope,
                    name: "Riley's laptop".to_string(),
                    identity_id,
                }),
                "{stored}"
            );
        }
    }
    assert_eq!(super::consented(CLERK_SCOPE), None);
    assert_eq!(
        super::consented(&format!("{CLERK_SCOPE} identity:x name:QQ")),
        None
    );
}

#[tokio::test]
async fn a_card_joins_the_sign_in_that_approved_it() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store, member) = library(&files).await;
    // The user has a local identity and signs in through an integration.
    store
        .ensure_local_portal_identity(member, Some("Riley"))
        .await
        .unwrap();
    let integration = store
        .link_portal_identity_to_user("audiobookshelf", "riley-abs", member, Some("Riley"))
        .await
        .unwrap();
    let cookie = "c".repeat(43);
    store
        .insert_portal_session(
            &hash_token(&cookie),
            integration.id,
            chrono::Utc::now() + chrono::Duration::days(1),
        )
        .await
        .unwrap();
    let app = routes(&state, UserCaller::User { user_id: member }, LOOPBACK);

    let verifier = verifier('d');
    let mut body = params(&verifier);
    body["approve"] = json!(true);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/clerk-consent")
                .header(header::CONTENT_TYPE, "application/json")
                .header(
                    header::COOKIE,
                    format!("{}={cookie}", crate::auth::PORTAL_SESSION_COOKIE),
                )
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let answer: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let redirect = url::Url::parse(answer["redirect"].as_str().unwrap()).unwrap();
    let code = redirect
        .query_pairs()
        .find(|(name, _)| name == "code")
        .map(|(_, value)| value.into_owned())
        .unwrap();
    let (status, _, answer) = call(
        &app,
        "POST",
        "/api/clerk/v1/token",
        Some(redeem(&code, &verifier)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");

    // The card sits beside the browser session, where its Sessions list
    // shows it and sign-out reaches it.
    let token = answer["token"].as_str().unwrap();
    let identity = store
        .get_clerk_session_identity(&hash_token(token), chrono::Duration::days(90))
        .await
        .unwrap()
        .expect("a clerk session");
    assert_eq!(identity.id, integration.id);
    let rows = store
        .list_portal_session_records_for_identity(integration.id)
        .await
        .unwrap();
    assert!(rows.iter().any(|row| row.kind == PortalSessionKind::Clerk));
}

#[tokio::test]
async fn a_patron_link_consent_redeems_for_a_person_sync_session() {
    let _dek = crate::auth::tests::process_dek_lock().await;
    let files = tempfile::tempdir().unwrap();
    let (state, store, member) = library(&files).await;
    let app = routes(&state, UserCaller::User { user_id: member }, LOOPBACK);
    let sync = |verifier: &str| {
        let mut params = params(verifier);
        params["scope"] = json!(PERSON_SYNC_SCOPE);
        params
    };

    let (status, _, page) = call(
        &app,
        "GET",
        &format!("/api/auth/clerk-consent?{}", query(&sync(&verifier('a')))),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{page}");
    assert_eq!(page["scope"], "person_sync");
    let (_, _, page) = call(
        &app,
        "GET",
        &format!("/api/auth/clerk-consent?{}", query(&params(&verifier('a')))),
        None,
    )
    .await;
    assert_eq!(page["scope"], "member");

    let verifier = verifier('p');
    let mut body = sync(&verifier);
    body["approve"] = json!(true);
    let (status, _, answer) = call(&app, "POST", "/api/auth/clerk-consent", Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let redirect = url::Url::parse(answer["redirect"].as_str().unwrap()).unwrap();
    let code = redirect
        .query_pairs()
        .find(|(name, _)| name == "code")
        .map(|(_, code)| code.into_owned())
        .expect("a code");
    let (status, _, answer) = call(
        &app,
        "POST",
        "/api/clerk/v1/token",
        Some(redeem(&code, &verifier)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let token = answer["token"].as_str().unwrap();

    // A patron link is not a library card: only the clerk socket takes it.
    assert!(store
        .get_clerk_session_identity(&hash_token(token), chrono::Duration::days(90))
        .await
        .unwrap()
        .is_none());
    let identity = store
        .get_person_sync_session_identity(&hash_token(token), chrono::Duration::days(90))
        .await
        .unwrap()
        .expect("a patron link session");
    assert_eq!(identity.user_id, Some(member));
    let rows = store
        .list_portal_session_records_for_identity(identity.id)
        .await
        .unwrap();
    assert!(rows
        .iter()
        .any(|row| row.kind == PortalSessionKind::PersonSync));
    // Signing out ends it like a card.
    assert!(store
        .delete_clerk_session(&hash_token(token))
        .await
        .unwrap());
}

#[tokio::test]
async fn a_patron_link_opens_no_library_route() {
    let (_state, app, store) = crate::auth::tests::phase2_harness("operator-token").await;
    let identity = store
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .expect("member identity");
    let token = "UGF0cm9ubGlua3Rva2VuZm9ydGhlc3luY29ubHl4eHg".to_owned();
    store
        .insert_clerk_session(
            &hash_token(&token),
            identity.id,
            chrono::Utc::now() + chrono::Duration::days(1),
            "Riley's branch",
            bookclerk_node_proto::ClerkScope::PersonSync,
        )
        .await
        .unwrap();
    let app = served(app, LOOPBACK);
    let link = (header::AUTHORIZATION, format!("Bookclerk-Clerk {token}"));
    for uri in [
        "/api/library/works",
        "/api/auth/sessions",
        "/api/discover/taste",
        "/api/me/notifications",
    ] {
        let (status, body) = with_header(&app, "GET", uri, link.clone()).await;
        assert!(
            status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN,
            "{uri}: {status} {body}"
        );
    }
    // Its branch ends it at the clerk sign-out route, with auth on.
    let (status, body) = with_header(&app, "POST", "/api/clerk/v1/sign-out", link.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(store
        .get_person_sync_session_identity(&hash_token(&token), chrono::Duration::days(90))
        .await
        .unwrap()
        .is_none());
    // Ending it again answers the same.
    let (status, _) = with_header(&app, "POST", "/api/clerk/v1/sign-out", link).await;
    assert_eq!(status, StatusCode::OK);
}
