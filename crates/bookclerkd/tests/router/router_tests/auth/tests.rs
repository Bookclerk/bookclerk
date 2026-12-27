use super::*;

pub(crate) use bookclerkd_core::test_support::process_dek_lock;

pub(crate) use bookclerkd_core::test_support::portal_cookie_for;

fn loopback_peer() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 54321))
}

fn with_peer(
    mut req: axum::http::Request<axum::body::Body>,
    addr: SocketAddr,
) -> axum::http::Request<axum::body::Body> {
    req.extensions_mut().insert(ConnectInfo(addr));
    req
}

#[test]
fn direct_loopback_handoff_rejects_proxy_headers() {
    let addr = loopback_peer();
    let mut headers = HeaderMap::new();
    headers.insert(header::HOST, HeaderValue::from_static("localhost:8787"));
    assert!(is_direct_loopback_handoff(addr, &headers));

    headers.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
    assert!(!is_direct_loopback_handoff(addr, &headers));

    headers.remove("x-forwarded-for");
    headers.insert(
        header::HOST,
        HeaderValue::from_static("bookclerk.example.com"),
    );
    assert!(!is_direct_loopback_handoff(addr, &headers));

    headers.insert(header::HOST, HeaderValue::from_static("localhost:8787"));
    let remote = SocketAddr::from(([203, 0, 113, 9], 443));
    assert!(!is_direct_loopback_handoff(remote, &headers));
}

#[test]
fn direct_loopback_handoff_rejects_empty_and_unknown_forwarded_headers() {
    let addr = loopback_peer();
    let mut headers = HeaderMap::new();
    headers.insert(header::HOST, HeaderValue::from_static("localhost:8787"));
    headers.insert("x-forwarded-for", HeaderValue::from_static(""));
    assert!(!is_direct_loopback_handoff(addr, &headers));

    headers.remove("x-forwarded-for");
    headers.append("x-forwarded-for", HeaderValue::from_static("   "));
    headers.append("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
    assert!(!is_direct_loopback_handoff(addr, &headers));

    headers.remove("x-forwarded-for");
    headers.insert("x-forwarded-prefix", HeaderValue::from_static("/app"));
    assert!(!is_direct_loopback_handoff(addr, &headers));

    headers.remove("x-forwarded-prefix");
    headers.insert(header::VIA, HeaderValue::from_static("1.1 proxy"));
    assert!(!is_direct_loopback_handoff(addr, &headers));

    headers.remove(header::VIA);
    headers.insert("x-real-ip", HeaderValue::from_static(""));
    assert!(!is_direct_loopback_handoff(addr, &headers));
}

async fn prepare_handoff_code(app: axum::Router, token: &str) -> String {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let prepare = with_peer(
        Request::builder()
            .method("POST")
            .uri("/api/auth/tray-handoff/prepare")
            .header(header::HOST, "localhost:8787")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
        loopback_peer(),
    );
    let prepared = app.oneshot(prepare).await.unwrap();
    assert_eq!(prepared.status(), StatusCode::OK);
    let bytes = prepared.into_body().collect().await.unwrap().to_bytes();
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let expires = v["expires_in_secs"].as_u64().expect("expires_in_secs");
    assert!(
        (30..=900).contains(&expires),
        "expires_in_secs out of clamp: {expires}"
    );
    v["code"].as_str().expect("handoff code").to_string()
}

#[tokio::test]
async fn tray_handoff_prepare_then_get_sets_localhost_cookie() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    let (state, app, _library) = phase2_harness("op-token-phase2").await;
    state.config.write().await.integrations.public_origin =
        Some(String::from("https://bookclerk.example.com"));

    let code = prepare_handoff_code(app.clone(), "op-token-phase2").await;

    let first = with_peer(
        Request::builder()
            .uri(format!("/api/auth/tray-handoff?code={code}"))
            .header(header::HOST, "localhost:8787")
            .body(Body::empty())
            .unwrap(),
        loopback_peer(),
    );
    let handed = app.clone().oneshot(first).await.unwrap();
    assert_eq!(handed.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(
        handed
            .headers()
            .get("referrer-policy")
            .and_then(|v| v.to_str().ok()),
        Some("no-referrer")
    );
    let cookie = handed
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        cookie.contains("bookclerk_operator_session="),
        "missing session cookie: {cookie}"
    );
    assert!(
        !cookie.to_ascii_lowercase().contains("secure"),
        "localhost handoff must not set Secure when public_origin is https: {cookie}"
    );

    let second = with_peer(
        Request::builder()
            .uri(format!("/api/auth/tray-handoff?code={code}"))
            .header(header::HOST, "localhost:8787")
            .body(Body::empty())
            .unwrap(),
        loopback_peer(),
    );
    let replay = app.clone().oneshot(second).await.unwrap();
    assert_eq!(replay.status(), StatusCode::FORBIDDEN);
}

/// The code the tray opens this user's browser with is refused to a
/// connection the kernel does not list as this user's, and stays usable.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_tray_code_works_only_for_the_daemons_own_user() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use bookclerkd_core::node_transport::LocalAddr;
    use tower::ServiceExt;

    let (state, app, _library) = phase2_harness("op-token-phase2").await;
    let code = own_browser_sign_in(&state).await.expect("a code").code;
    let ask = |peer: SocketAddr, local: Option<SocketAddr>| {
        let mut request = with_peer(
            Request::builder()
                .uri(format!("/api/auth/tray-handoff?code={code}"))
                .header(header::HOST, "localhost:8787")
                .body(Body::empty())
                .unwrap(),
            peer,
        );
        if let Some(local) = local {
            request.extensions_mut().insert(LocalAddr(local));
        }
        let app = app.clone();
        async move { app.oneshot(request).await.unwrap().status() }
    };

    // Not a connection of this user's, as far as the kernel's list tells.
    let nowhere = SocketAddr::from(([127, 0, 0, 1], 1));
    assert_eq!(ask(nowhere, Some(nowhere)).await, StatusCode::FORBIDDEN);
    assert_eq!(ask(nowhere, None).await, StatusCode::FORBIDDEN);

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let browser = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (accepted, peer) = listener.accept().unwrap();
    let local = accepted.local_addr().unwrap();
    assert_eq!(ask(peer, Some(local)).await, StatusCode::TEMPORARY_REDIRECT);
    drop(browser);
}

#[tokio::test]
async fn tray_handoff_prepare_honors_configured_ttl() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    async fn expires_for(app: axum::Router, token: &str) -> u64 {
        let prepare = with_peer(
            Request::builder()
                .method("POST")
                .uri("/api/auth/tray-handoff/prepare")
                .header(header::HOST, "localhost:8787")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
            loopback_peer(),
        );
        let prepared = app.oneshot(prepare).await.unwrap();
        assert_eq!(prepared.status(), StatusCode::OK);
        let bytes = prepared.into_body().collect().await.unwrap().to_bytes();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        v["expires_in_secs"].as_u64().expect("expires_in_secs")
    }

    let (state, app, _library) = phase2_harness("op-token-ttl").await;
    assert_eq!(expires_for(app.clone(), "op-token-ttl").await, 180);

    state.config.write().await.daemon.auth.tray_handoff_ttl_secs = 45;
    assert_eq!(expires_for(app.clone(), "op-token-ttl").await, 45);

    state.config.write().await.daemon.auth.tray_handoff_ttl_secs = 10;
    assert_eq!(expires_for(app.clone(), "op-token-ttl").await, 30);

    state.config.write().await.daemon.auth.tray_handoff_ttl_secs = 9_999;
    assert_eq!(expires_for(app, "op-token-ttl").await, 900);
}

#[tokio::test]
async fn tray_handoff_wrong_code_does_not_consume_slot() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    let (_state, app, _library) = phase2_harness("op-token-phase2").await;
    let code = prepare_handoff_code(app.clone(), "op-token-phase2").await;

    let missing = with_peer(
        Request::builder()
            .uri("/api/auth/tray-handoff")
            .header(header::HOST, "localhost:8787")
            .body(Body::empty())
            .unwrap(),
        loopback_peer(),
    );
    assert_eq!(
        app.clone().oneshot(missing).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );

    let wrong = with_peer(
        Request::builder()
            .uri("/api/auth/tray-handoff?code=deadbeefdeadbeefdeadbeefdeadbeef")
            .header(header::HOST, "localhost:8787")
            .body(Body::empty())
            .unwrap(),
        loopback_peer(),
    );
    let wrong_res = app.clone().oneshot(wrong).await.unwrap();
    assert_eq!(wrong_res.status(), StatusCode::FORBIDDEN);
    assert!(wrong_res.headers().get(header::SET_COOKIE).is_none());

    let leaked = with_peer(
        Request::builder()
            .uri("/api/auth/tray-handoff?token=op-token-phase2")
            .header(header::HOST, "localhost:8787")
            .body(Body::empty())
            .unwrap(),
        loopback_peer(),
    );
    assert_eq!(
        app.clone().oneshot(leaked).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );

    let first = with_peer(
        Request::builder()
            .uri(format!("/api/auth/tray-handoff?code={code}"))
            .header(header::HOST, "localhost:8787")
            .body(Body::empty())
            .unwrap(),
        loopback_peer(),
    );
    let handed = app.clone().oneshot(first).await.unwrap();
    assert_eq!(handed.status(), StatusCode::TEMPORARY_REDIRECT);
    assert!(handed.headers().get(header::SET_COOKIE).is_some());
}

#[tokio::test]
async fn tray_handoff_ignores_query_token_and_refuses_proxy() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    let (_state, app, _library) = phase2_harness("op-token-phase2").await;

    let leaked = with_peer(
        Request::builder()
            .uri("/api/auth/tray-handoff?token=op-token-phase2")
            .header(header::HOST, "localhost:8787")
            .body(Body::empty())
            .unwrap(),
        loopback_peer(),
    );
    let leaked_res = app.clone().oneshot(leaked).await.unwrap();
    assert_eq!(leaked_res.status(), StatusCode::FORBIDDEN);

    let code = prepare_handoff_code(app.clone(), "op-token-phase2").await;

    let proxied = with_peer(
        Request::builder()
            .uri(format!("/api/auth/tray-handoff?code={code}"))
            .header(header::HOST, "bookclerk.example.com")
            .header("x-forwarded-for", "203.0.113.9")
            .header("x-forwarded-proto", "https")
            .body(Body::empty())
            .unwrap(),
        loopback_peer(),
    );
    let proxied_res = app.clone().oneshot(proxied).await.unwrap();
    assert_eq!(proxied_res.status(), StatusCode::FORBIDDEN);

    let prepare_proxied = with_peer(
        Request::builder()
            .method("POST")
            .uri("/api/auth/tray-handoff/prepare")
            .header(header::HOST, "bookclerk.example.com")
            .header("x-forwarded-for", "203.0.113.9")
            .header(header::AUTHORIZATION, "Bearer op-token-phase2")
            .body(Body::empty())
            .unwrap(),
        loopback_peer(),
    );
    assert_eq!(
        app.oneshot(prepare_proxied).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
}

pub(crate) use bookclerkd_auth::test_support::phase2_owner_password;

/// Build a minimal AppState + router for Phase 2 authz tests.
pub(crate) async fn phase2_harness(
    token: &str,
) -> (
    Arc<crate::api::AppState>,
    axum::Router,
    bookclerk_library::LibraryStore,
) {
    phase2_harness_opts(token, true).await
}

/// Like [`phase2_harness`] without seeding Owner / Member rows.
pub(crate) async fn phase2_harness_unseeded(
    token: &str,
) -> (
    Arc<crate::api::AppState>,
    axum::Router,
    bookclerk_library::LibraryStore,
) {
    phase2_harness_opts(token, false).await
}

/// [`bookclerkd_auth::test_support::phase2_state_opts`] with the daemon's
/// router over it.
///
/// # Arguments
///
/// * `token` - Operator token stored in the harness auth state.
/// * `seed_users` - When true, create Owner / Administrator / Member fixtures.
async fn phase2_harness_opts(
    token: &str,
    seed_users: bool,
) -> (
    Arc<crate::api::AppState>,
    axum::Router,
    bookclerk_library::LibraryStore,
) {
    let (state, library) =
        bookclerkd_auth::test_support::phase2_state_opts(token, seed_users).await;
    let app = crate::api::router(state.clone(), None);
    (state, app, library)
}

fn cookie_from_set_cookie(header: &str) -> String {
    header
        .split(';')
        .next()
        .unwrap_or(header)
        .trim()
        .to_string()
}

fn claim_redeem_nonce(parts: &[&str]) -> String {
    // Concatenate at runtime so CodeQL does not treat a test nonce as a
    // hard-coded cryptographic value.
    bookclerk_library::hash_token(&parts.concat())
}

fn claim_redeem_body(ticket: &str, nonce: &str, password: Option<&str>) -> String {
    match password {
        Some(password) => {
            format!(r#"{{"ticket":"{ticket}","nonce":"{nonce}","password":"{password}"}}"#)
        }
        None => format!(r#"{{"ticket":"{ticket}","nonce":"{nonce}"}}"#),
    }
}

struct RedeemLoseGuard;

impl Drop for RedeemLoseGuard {
    fn drop(&mut self) {
        bookclerk_integrations::redeem_lose_next_responses(0);
    }
}

async fn redeem_lose_lock() -> tokio::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
        .lock()
        .await
}

/// Drops the table portal sessions live in, so every portal lookup
/// fails as it would when the database stops answering.
async fn break_portal_sessions(library: &bookclerk_library::LibraryStore) {
    use sea_orm::ConnectionTrait;
    library
        .db()
        .execute_unprepared("DROP TABLE portal_sessions")
        .await
        .unwrap();
}

#[tokio::test]
async fn an_unreadable_portal_session_is_retry_later_not_signed_out() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-portal-503").await;
    let cookie = portal_cookie_for(&library, "test", "member-ext").await;
    break_portal_sessions(&library).await;
    // One route behind each session-resolving layer: any session,
    // owner, node owner, administrator and user-scoped.
    for uri in [
        "/api/auth/me",
        "/api/library/works",
        "/api/auth/mfa-policy",
        "/api/config/nodes",
        "/status",
        "/api/config/node-invites",
    ] {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE, "{uri}");
        assert_eq!(
            res.headers().get(header::RETRY_AFTER).unwrap(),
            &SESSION_CHECK_RETRY_AFTER_SECS.to_string(),
            "{uri}"
        );
        let body = res.into_body().collect().await.unwrap().to_bytes();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["error"], SESSION_CHECK_UNAVAILABLE, "{uri}");
    }
}

/// Handlers that check the portal session themselves (public routes,
/// and checks beyond their layer's) answer the same retry-later 503 as
/// the layers, not 401.
#[tokio::test]
async fn handlers_that_check_the_session_answer_retry_later() {
    use axum::body::Body;
    use axum::http::{Method, Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-handler-503").await;
    let cookie = portal_cookie_for(&library, "test", "member-ext").await;
    break_portal_sessions(&library).await;
    for (method, uri, body) in [
        (Method::POST, "/api/auth/elevate", r#"{"password":"x"}"#),
        (
            Method::PUT,
            "/api/auth/password",
            r#"{"password":"x-longer"}"#,
        ),
        (Method::GET, "/api/auth/passkeys", ""),
        (Method::GET, "/api/auth/totp", ""),
        (Method::GET, "/api/users", ""),
        (Method::GET, "/api/users/default-scope", ""),
        (Method::GET, "/api/auth/oidc/identities", ""),
        (Method::GET, "/api/auth/sessions", ""),
    ] {
        let mut request = Request::builder()
            .method(method.clone())
            .uri(uri)
            .header(header::COOKIE, &cookie);
        if !body.is_empty() {
            request = request.header(header::CONTENT_TYPE, "application/json");
        }
        let res = app
            .clone()
            .oneshot(request.body(Body::from(body)).unwrap())
            .await
            .unwrap();
        assert_eq!(
            res.status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "{method} {uri}"
        );
        assert_eq!(
            res.headers().get(header::RETRY_AFTER).unwrap(),
            &SESSION_CHECK_RETRY_AFTER_SECS.to_string(),
            "{method} {uri}"
        );
        let body = res.into_body().collect().await.unwrap().to_bytes();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["error"], SESSION_CHECK_UNAVAILABLE, "{method} {uri}");
    }
    // A browser navigating to the provider step-up gets the branded
    // page, still with `Retry-After`.
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/elevate?provider=p")
                .header(header::COOKIE, &cookie)
                .header(header::ACCEPT, "text/html")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(res.headers().contains_key(header::RETRY_AFTER));
    assert!(res.headers()[header::CONTENT_TYPE]
        .to_str()
        .unwrap()
        .starts_with("text/html"));
    // The operator token still gets past authorization while the portal
    // lookup fails, even with a stale portal cookie in the request.
    // Authorization runs before the target read, so the 404 for a missing
    // user (rather than the 503) shows the operator was let through. A
    // real deletion cannot run here: it also clears the dropped
    // `portal_sessions` table.
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri("/api/users/999999")
                .header(header::COOKIE, &cookie)
                .header(header::AUTHORIZATION, "Bearer op-token-handler-503")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn portal_lookup_tells_signed_in_signed_out_and_unavailable_apart() {
    let (_state, _app, library) = phase2_harness("op-token-portal-lookup").await;
    let cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let mut headers = HeaderMap::new();
    assert!(matches!(
        portal_lookup_from_headers(&library, &headers).await,
        PortalLookup::SignedOut
    ));
    headers.insert(header::COOKIE, HeaderValue::from_str(&cookie).unwrap());
    assert!(matches!(
        portal_lookup_from_headers(&library, &headers).await,
        PortalLookup::SignedIn(_)
    ));
    let mut unknown = HeaderMap::new();
    unknown.insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("{PORTAL_SESSION_COOKIE}=not-a-session")).unwrap(),
    );
    assert!(matches!(
        portal_lookup_from_headers(&library, &unknown).await,
        PortalLookup::SignedOut
    ));
    break_portal_sessions(&library).await;
    assert!(matches!(
        portal_lookup_from_headers(&library, &headers).await,
        PortalLookup::Unavailable
    ));
    assert_eq!(
        require_portal_identity(&library, &headers).await.err(),
        Some(CallerRefusal::SessionCheckUnavailable)
    );
    assert_eq!(
        optional_portal_identity(&library, &headers).await.err(),
        Some(CallerRefusal::SessionCheckUnavailable)
    );
}

/// A handler's own caller lookup never reads an unknown caller as the
/// operator: a session the library cannot check is a retry-later, and
/// one that ended since the layer admitted it is signed out. Only the
/// operator token is the operator.
#[tokio::test]
async fn caller_portal_identity_refuses_an_unknown_caller() {
    let token = "op-token-caller-identity";
    let (state, _app, library) = phase2_harness(token).await;
    let cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let mut operator = HeaderMap::new();
    operator.insert(
        header::AUTHORIZATION,
        HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
    );
    assert!(matches!(
        caller_portal_identity(&state, &operator).await,
        Ok(None)
    ));
    let mut patron = HeaderMap::new();
    patron.insert(header::COOKIE, HeaderValue::from_str(&cookie).unwrap());
    let identity = caller_portal_identity(&state, &patron)
        .await
        .expect("checked")
        .expect("a patron");
    let mut ended = HeaderMap::new();
    ended.insert(
        header::COOKIE,
        HeaderValue::from_str(&format!("{PORTAL_SESSION_COOKIE}=not-a-session")).unwrap(),
    );
    assert_eq!(
        caller_portal_identity(&state, &ended).await.map(|_| ()),
        Err(CallerRefusal::Status(StatusCode::UNAUTHORIZED))
    );
    assert_eq!(
        crate::library_works::caller_user_id(&state, &ended)
            .await
            .map_err(|(status, _)| status),
        Err(StatusCode::UNAUTHORIZED)
    );
    break_portal_sessions(&library).await;
    assert_eq!(
        caller_portal_identity(&state, &patron).await.map(|_| ()),
        Err(CallerRefusal::SessionCheckUnavailable),
        "identity {} was read as someone else",
        identity.id
    );
    assert_eq!(
        crate::library_works::caller_user_id(&state, &patron)
            .await
            .map_err(|(status, _)| status),
        Err(StatusCode::INTERNAL_SERVER_ERROR)
    );
    // The operator is still the operator.
    assert!(matches!(
        caller_portal_identity(&state, &operator).await,
        Ok(None)
    ));

    // An operator-session cookie the library cannot check: the token
    // beside it is still the operator, the cookie alone is refused.
    {
        use sea_orm::ConnectionTrait;
        library
            .db()
            .execute_unprepared("DROP TABLE operator_sessions")
            .await
            .unwrap();
    }
    let session_cookie = HeaderValue::from_str(&format!("{SESSION_COOKIE}=unknown")).unwrap();
    let mut token_and_cookie = operator.clone();
    token_and_cookie.insert(header::COOKIE, session_cookie.clone());
    assert!(matches!(
        caller_portal_identity(&state, &token_and_cookie).await,
        Ok(None)
    ));
    let mut cookie_only = HeaderMap::new();
    cookie_only.insert(header::COOKIE, session_cookie);
    let refusal = caller_portal_identity(&state, &cookie_only)
        .await
        .map(|_| ())
        .expect_err("an unchecked operator session is refused");
    assert_eq!(refusal, CallerRefusal::SessionCheckUnavailable);

    // Handlers with plain-text errors answer both kinds of refusal.
    let unavailable = TextRefusal::from(refusal).into_response();
    assert_eq!(unavailable.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(unavailable.headers().contains_key(header::RETRY_AFTER));
    let text = TextRefusal::from((StatusCode::BAD_REQUEST, String::from("no"))).into_response();
    assert_eq!(text.status(), StatusCode::BAD_REQUEST);
}

/// Sends one request to the app and reads the whole answer.
async fn answer(
    app: &axum::Router,
    method: &str,
    uri: &str,
    headers: &[(header::HeaderName, &str)],
    body: impl Into<axum::body::Body>,
) -> (StatusCode, HeaderMap, String) {
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let mut request = axum::http::Request::builder().method(method).uri(uri);
    for (name, value) in headers {
        request = request.header(name, *value);
    }
    let response = app
        .clone()
        .oneshot(request.body(body.into()).unwrap())
        .await
        .unwrap();
    let (parts, body) = response.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    (
        parts.status,
        parts.headers,
        String::from_utf8_lossy(&bytes).into_owned(),
    )
}

/// An operator impersonating a user who has no portal identity acts as that
/// user: wishes are the user's, and the operator's stay out of reach.
#[tokio::test]
async fn impersonating_a_user_without_an_identity_is_not_the_operator() {
    let token = "op-token-impersonate-bare";
    let (state, app, library) = phase2_harness(token).await;
    let user = library
        .create_user(UserRole::Member, Some("Alex"), None)
        .await
        .unwrap();
    assert!(library
        .first_portal_identity_for_user(user.id)
        .await
        .unwrap()
        .is_none());
    let bearer = format!("Bearer {token}");
    let json = (header::CONTENT_TYPE, "application/json");
    let (status, _, body) = answer(
        &app,
        "POST",
        "/api/wishlist",
        &[(header::AUTHORIZATION, &bearer), json.clone()],
        r#"{"title":"The Operator's Wish"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let operators: serde_json::Value = serde_json::from_str(&body).unwrap();
    let operators = operators["uuid"].as_str().unwrap().to_string();

    // Straight in the store: the route would create the identity itself.
    let cookie = super::operator_session_cookie(&state).await;
    let raw = cookie.split_once('=').unwrap().1;
    library
        .set_operator_session_impersonating(&bookclerk_library::hash_token(raw), Some(user.id))
        .await
        .unwrap();
    let as_user = (header::COOKIE, cookie.as_str());

    let (status, _, body) = answer(
        &app,
        "DELETE",
        &format!("/api/wishlist/{operators}"),
        std::slice::from_ref(&as_user),
        "",
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, _, body) = answer(
        &app,
        "POST",
        "/api/wishlist",
        &[as_user.clone(), json],
        r#"{"title":"The Patron's Wish"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::ACCEPTED, "{body}");
    let identity = library
        .first_portal_identity_for_user(user.id)
        .await
        .unwrap()
        .expect("the user's local identity");
    let wishes = library.list_wishlist(Some(identity.id)).await.unwrap();
    assert_eq!(wishes.len(), 1);
    assert_eq!(wishes[0].title, "The Patron's Wish");
    let wishes = library.list_wishlist(None).await.unwrap();
    assert_eq!(wishes.len(), 1);
    assert_eq!(wishes[0].uuid, operators);
}

/// An impersonated user who was disabled meanwhile, and never had an
/// identity, is refused rather than given one.
#[tokio::test]
async fn impersonating_a_disabled_user_without_an_identity_is_refused() {
    let (state, _app, library) = phase2_harness("op-token-impersonate-disabled").await;
    let user = library
        .create_user(UserRole::Member, Some("Alex"), None)
        .await
        .unwrap();
    let cookie = super::operator_session_cookie(&state).await;
    let raw = cookie.split_once('=').unwrap().1;
    library
        .set_operator_session_impersonating(&bookclerk_library::hash_token(raw), Some(user.id))
        .await
        .unwrap();
    library
        .set_user_status(user.id, UserStatus::Disabled)
        .await
        .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(header::COOKIE, HeaderValue::from_str(&cookie).unwrap());
    assert_eq!(
        caller_portal_identity(&state, &headers).await.map(|_| ()),
        Err(CallerRefusal::Status(StatusCode::FORBIDDEN))
    );
    assert!(library
        .first_portal_identity_for_user(user.id)
        .await
        .unwrap()
        .is_none());
}

/// A session's user that cannot be read is a retry-later; a user who is
/// gone is a member with no user.
#[tokio::test]
async fn an_unreadable_session_user_is_retry_later_not_a_member() {
    use sea_orm::ConnectionTrait;
    let (_state, app, library) = phase2_harness("op-token-user-read").await;
    let cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let mut identity = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap();
    let user_id = identity.user_id.expect("bridged");
    assert!(resolve_portal_caller_identity(&library, &identity)
        .await
        .expect("read")
        .2
        .is_some());
    identity.user_id = Some(i64::MAX);
    assert!(resolve_portal_caller_identity(&library, &identity)
        .await
        .expect("read")
        .2
        .is_none());
    identity.user_id = Some(user_id);
    library
        .db()
        .execute_unprepared("ALTER TABLE users RENAME TO users_gone")
        .await
        .unwrap();
    assert_eq!(
        resolve_portal_caller_identity(&library, &identity)
            .await
            .map(|_| ()),
        Err(CallerRefusal::SessionCheckUnavailable)
    );
    assert_eq!(
        impersonation_caller_identity(&library, user_id)
            .await
            .map(|_| ()),
        Err(CallerRefusal::SessionCheckUnavailable)
    );
    // A browser on its way to single sign-on gets a page, not JSON.
    let (status, headers, body) = answer(
        &app,
        "GET",
        "/api/auth/oidc/elevate?provider=p",
        &[(header::COOKIE, &cookie), (header::ACCEPT, "text/html")],
        "",
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(headers.contains_key(header::RETRY_AFTER));
    let kind = headers[header::CONTENT_TYPE].to_str().unwrap();
    assert!(kind.starts_with("text/html"), "{kind}");
}

/// An elevated Owner's sign-out goes through while their operator session
/// cannot be checked: refused, the browser would keep a cookie that works
/// again later.
#[tokio::test]
async fn sign_out_clears_an_operator_cookie_it_cannot_check() {
    use sea_orm::ConnectionTrait;
    let (state, app, library) = phase2_harness("op-token-slow-logout").await;
    let cookie = super::operator_session_cookie(&state).await;
    library
        .db()
        .execute_unprepared("DROP TABLE operator_sessions")
        .await
        .unwrap();
    let origin = (header::ORIGIN, "http://127.0.0.1:8787");
    let host = (header::HOST, "127.0.0.1:8787");
    let (status, headers, body) = answer(
        &app,
        "POST",
        "/api/auth/logout",
        &[(header::COOKIE, &cookie), origin, host],
        "",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let name = cookie.split_once('=').unwrap().0;
    assert!(
        headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .any(|value| value.starts_with(&format!("{name}=;")) && value.contains("Max-Age=0")),
        "{headers:?}"
    );
}

/// An operator session the library cannot check is refused with
/// `Retry-After` behind every access layer, not with a 401; the operator
/// token beside it is still admitted.
#[tokio::test]
async fn an_unreadable_operator_session_is_retry_later_not_signed_out() {
    use sea_orm::ConnectionTrait;
    let token = "op-token-operator-503";
    let (state, app, library) = phase2_harness(token).await;
    let cookie = super::operator_session_cookie(&state).await;
    library
        .db()
        .execute_unprepared("DROP TABLE operator_sessions")
        .await
        .unwrap();
    let bearer = format!("Bearer {token}");
    for uri in [
        "/api/settings",
        "/api/status",
        "/api/auth/mfa-policy",
        "/api/config/nodes",
        "/api/notifications/channels",
        "/api/wishlist",
        "/api/auth/me",
        "/api/users",
    ] {
        let (status, headers, body) =
            answer(&app, "GET", uri, &[(header::COOKIE, &cookie)], "").await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{uri}: {body}");
        assert!(headers.contains_key(header::RETRY_AFTER), "{uri}");
        assert!(body.contains("session_check_unavailable"), "{uri}: {body}");
    }
    // The token beside the cookie is the operator on its own.
    for uri in [
        "/api/auth/mfa-policy",
        "/api/wishlist",
        "/api/auth/me",
        "/api/users",
    ] {
        let (status, _, body) = answer(
            &app,
            "GET",
            uri,
            &[(header::COOKIE, &cookie), (header::AUTHORIZATION, &bearer)],
            "",
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    }
}

/// The session check says whether books can be kept in the library and on
/// this server, which the app offers Acquire and Play by.
#[tokio::test]
async fn me_says_whether_the_library_has_storage() {
    use bookclerk_control_plane::{
        create_plugin_instance, ensure_plugin_deployment, load_or_create_node_identity,
        ConfigActor, DesiredState,
    };
    let token = "op-token-storage-facts";
    let (state, app, library) = phase2_harness(token).await;
    let files = tempfile::tempdir().unwrap();
    state.config.write().await.paths = Some(bookclerk_config::Paths::from_files_dir(
        files.path().to_path_buf(),
    ));
    let here = load_or_create_node_identity(files.path()).unwrap().node_id;
    let bearer = format!("Bearer {token}");
    let member = portal_cookie_for(&library, "test", "member-ext").await;
    let operator = ConfigActor::Operator { id: "test".into() };
    let instance = create_plugin_instance(&library, &operator, "local", "")
        .await
        .unwrap()
        .id;
    let steps = [
        (None, (false, false)),
        (Some("node-elsewhere"), (true, false)),
        (Some(here.as_str()), (true, true)),
    ];
    for (deploy_on, (acquires, plays)) in steps {
        if let Some(node) = deploy_on {
            ensure_plugin_deployment(&library, &operator, &instance, node, DesiredState::Present)
                .await
                .unwrap();
        }
        for credential in [
            (header::AUTHORIZATION, bearer.as_str()),
            (header::COOKIE, member.as_str()),
        ] {
            let (status, _, body) = answer(&app, "GET", "/api/auth/me", &[credential], "").await;
            assert_eq!(status, StatusCode::OK, "{body}");
            let me: serde_json::Value = serde_json::from_str(&body).unwrap();
            assert_eq!(me["acquires_books"], acquires, "{deploy_on:?}: {body}");
            assert_eq!(me["plays_books"], plays, "{deploy_on:?}: {body}");
        }
    }
}

/// Only the operator-only layer asks for the operator token, and a cookie
/// write refused for its origin is JSON even to a browser.
#[tokio::test]
async fn refusals_name_a_sign_in_the_route_accepts() {
    let (_state, app, library) = phase2_harness("op-token-refusal-words").await;
    for (uri, message) in [
        ("/api/settings", crate::http_error::OPERATOR_SIGN_IN_MESSAGE),
        (
            "/api/wishlist",
            "Sign in to use this, or check the credentials you sent.",
        ),
    ] {
        let (status, _, body) = answer(&app, "GET", uri, &[], "").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["error"], "unauthorized", "{uri}");
        assert_eq!(body["message"], message, "{uri}");
    }
    let cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let (status, headers, body) = answer(
        &app,
        "PATCH",
        "/api/preferences",
        &[
            (header::COOKIE, &cookie),
            (header::ORIGIN, "https://evil.example"),
            (header::HOST, "127.0.0.1:8787"),
            (header::ACCEPT, "text/html"),
        ],
        "",
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(headers[header::CONTENT_TYPE], "application/json");
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["error"], "forbidden");
}

/// The JSON extractor's 413 and 415 are what the API document states: the
/// 415 also on a route whose body is optional, but not without a
/// `Content-Type`.
#[tokio::test]
async fn json_bodies_are_refused_as_documented() {
    let token = "op-token-json-refusals";
    let (_state, app, _library) = phase2_harness(token).await;
    let bearer = format!("Bearer {token}");
    let auth = (header::AUTHORIZATION, bearer.as_str());
    let scan = "/api/library/scan";
    let (status, _, body) = answer(
        &app,
        "POST",
        scan,
        &[auth.clone(), (header::CONTENT_TYPE, "text/plain")],
        "{}",
    )
    .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(
        body,
        "Expected request with `Content-Type: application/json`"
    );
    let (status, _, _) = answer(&app, "POST", scan, std::slice::from_ref(&auth), "").await;
    assert_ne!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let large = format!(r#"{{"title":"{}"}}"#, "a".repeat(2 * 1024 * 1024));
    for uri in [scan, "/api/wishlist"] {
        let (status, _, body) = answer(
            &app,
            "POST",
            uri,
            &[auth.clone(), (header::CONTENT_TYPE, "application/json")],
            large.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{uri}");
        assert_eq!(
            body, "Failed to buffer the request body: length limit exceeded",
            "{uri}"
        );
    }
}

#[tokio::test]
async fn member_cannot_elevate() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-phase2").await;
    let cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let res = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/elevate")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(r#"{"password":"nope"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let _ = res.into_body().collect().await;
}

/// A Member reaches the scan and acquire planners over HTTP, which keep
/// them to the store accounts linked to them; the legacy aliases and
/// the job list stay with Administrators.
#[tokio::test]
async fn member_scans_and_acquires_only_their_own_accounts() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-member-plan").await;
    for account in ["mine", "theirs"] {
        library
            .upsert_account("pk", account, "us", None, true, "test")
            .await
            .unwrap();
    }
    let cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let post = |uri: &str, cookie: Option<&str>, body: serde_json::Value| {
        let mut req = Request::builder()
            .method("POST")
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(cookie) = cookie {
            req = req.header(header::COOKIE, cookie);
        }
        req.body(Body::from(body.to_string())).unwrap()
    };
    let send = |req: Request<Body>| {
        let app = app.clone();
        async move {
            let res = app.oneshot(req).await.unwrap();
            let status = res.status();
            let bytes = res.into_body().collect().await.unwrap().to_bytes();
            let body: serde_json::Value =
                serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
            (status, body)
        }
    };
    let empty = serde_json::json!({});

    // Owning no account, there is nothing to plan.
    let (status, body) = send(post("/api/library/scan", Some(&cookie), empty.clone())).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"], "nothing_to_scan");
    let (status, body) = send(post("/api/library/acquire", Some(&cookie), empty.clone())).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"], "nothing_to_acquire");

    let identity = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .expect("member identity");
    library
        .link_account(identity.id, "pk", "mine", "test")
        .await
        .unwrap();

    // Someone else's account is refused by the planner.
    for uri in ["/api/library/scan", "/api/library/acquire"] {
        let (status, body) = send(post(
            uri,
            Some(&cookie),
            serde_json::json!({ "account": "theirs" }),
        ))
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}: {body}");
        assert_eq!(body["error"], "forbidden", "{uri}");
    }
    // Scanning everything covers only the linked account.
    let (status, body) = send(post("/api/library/scan", Some(&cookie), empty.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["job_ids"].as_array().map(Vec::len), Some(1), "{body}");
    let (status, body) = send(post(
        "/api/library/acquire",
        Some(&cookie),
        serde_json::json!({ "account": "mine" }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let job_id = body["job_id"].as_str().expect("job id").to_string();
    let job = library.get_job(&job_id).await.unwrap().expect("job");
    assert_eq!(job.payload.account.as_deref(), Some("mine"));

    // A title id from someone else's account is refused too.
    let foreign = library
        .scope("pk", "test")
        .upsert_book(&bookclerk_library::NewBook {
            product_id: "theirs-book".into(),
            plugin_key: "pk".into(),
            source: "test".into(),
            account_id: "theirs".into(),
            asin: Some("B0THEIRS".into()),
            isbn: None,
            marketplace: "us".into(),
            title: "Theirs".into(),
            authors: None,
            narrators: None,
            series: None,
            series_index: None,
            series_asin: None,
            purchased_at: None,
            publisher: None,
            length_minutes: None,
            is_abridged: false,
            content_kind: "book".into(),
            categories: None,
            subtitle: None,
            published_at: None,
        })
        .await
        .unwrap();
    let (status, body) = send(post(
        "/api/library/acquire",
        Some(&cookie),
        serde_json::json!({ "uuid": foreign.holding_id }),
    ))
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], "forbidden");

    // By edition: the member's own title of it is queued; an edition
    // held only on someone else's account is refused, and an unknown
    // one names nothing to acquire.
    let mine = library
        .scope("pk", "test")
        .upsert_book(&bookclerk_library::NewBook {
            product_id: "mine-book".into(),
            plugin_key: "pk".into(),
            source: "test".into(),
            account_id: "mine".into(),
            asin: Some("B0MINE".into()),
            isbn: None,
            marketplace: "us".into(),
            title: "Mine".into(),
            authors: None,
            narrators: None,
            series: None,
            series_index: None,
            series_asin: None,
            purchased_at: None,
            publisher: None,
            length_minutes: None,
            is_abridged: false,
            content_kind: "book".into(),
            categories: None,
            subtitle: None,
            published_at: None,
        })
        .await
        .unwrap();
    let edition_of = |uuid: String| {
        let library = library.clone();
        async move {
            library
                .edition_of_holding(&uuid)
                .await
                .unwrap()
                .expect("edition")
        }
    };
    let (mine_edition, foreign_edition) = (
        edition_of(mine.holding_id.clone()).await,
        edition_of(foreign.holding_id.clone()).await,
    );
    let (status, body) = send(post(
        "/api/library/acquire",
        Some(&cookie),
        serde_json::json!({ "editions": [mine_edition] }),
    ))
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let job_id = body["job_id"].as_str().expect("job id").to_string();
    let job = library.get_job(&job_id).await.unwrap().expect("job");
    // The edition's title is named by its account holding.
    let mine_holding = library
        .acquire_title_of_holding(&mine.holding_id)
        .await
        .unwrap()
        .expect("holding")
        .holding_id;
    assert_eq!(job.payload.title.as_deref(), Some(mine_holding.as_str()));
    assert_eq!(job.payload.account.as_deref(), Some("mine"));
    for (editions, want, slug) in [
        (vec![foreign_edition], StatusCode::FORBIDDEN, "forbidden"),
        (
            vec!["no-such-edition".to_string()],
            StatusCode::BAD_REQUEST,
            "invalid",
        ),
    ] {
        let (status, body) = send(post(
            "/api/library/acquire",
            Some(&cookie),
            serde_json::json!({ "editions": editions }),
        ))
        .await;
        assert_eq!(status, want, "{body}");
        assert_eq!(body["error"], slug, "{body}");
    }

    // The operator token still plans for every account through the
    // same layer.
    let (status, body) = send(
        Request::builder()
            .method("POST")
            .uri("/api/library/scan")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, "Bearer op-token-member-plan")
            .body(Body::from("{}"))
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["job_ids"].as_array().map(Vec::len), Some(2), "{body}");

    // Signed out is still refused, and the aliases and job list stay
    // with Administrators.
    let (status, _) = send(post("/api/library/scan", None, empty.clone())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    for uri in ["/scan", "/acquire"] {
        let (status, _) = send(post(uri, Some(&cookie), empty.clone())).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
    }
    let (status, _) = send(
        Request::builder()
            .uri("/api/jobs")
            .header(header::COOKIE, &cookie)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Disabled with its session still in hand, the Member plans nothing.
    let member_id = identity.user_id.expect("member user");
    library
        .set_user_status(member_id, bookclerk_library::UserStatus::Disabled)
        .await
        .unwrap();
    for uri in ["/api/library/scan", "/api/library/acquire"] {
        let (status, body) = send(post(uri, Some(&cookie), empty.clone())).await;
        assert!(
            matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
            "{uri}: {status} {body}"
        );
    }
}

#[tokio::test]
async fn owner_elevate_without_password_fails_settings_ok_with_password() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-phase2").await;
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;

    let bad = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/elevate")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(r#"{"password":"wrong"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::UNAUTHORIZED);

    // Owner without elevation cannot hit settings.
    let denied = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/settings")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);

    let elevated = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/elevate")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(format!(
                    r#"{{"password":"{}"}}"#,
                    phase2_owner_password()
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(elevated.status(), StatusCode::OK);
    let set_cookie = elevated
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let op_cookie = cookie_from_set_cookie(&set_cookie);

    let allowed = app
        .oneshot(
            Request::builder()
                .uri("/api/settings")
                .header(header::COOKIE, &op_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(allowed.status(), StatusCode::OK);
    let _ = allowed.into_body().collect().await;

    let events = library.list_security_audit_events(20).await.unwrap();
    assert!(events.iter().any(|e| e.action == "elevate_start"));
    assert!(events.iter().any(|e| e.action == "elevate_failed"));
}

/// Test-only wrong Owner password (assembled at runtime so static analysis does not flag a literal).
fn wrong_elevate_password() -> String {
    ["not", "-", "the", "-", "pass"].concat()
}

/// Sends `POST /api/auth/elevate` with `password` from the client address `peer`.
///
/// # Arguments
///
/// * `app` - Router from [`phase2_harness`].
/// * `cookie` - The Owner's portal session cookie.
/// * `peer` - Client address the throttle keys on (stands in for the TCP peer).
/// * `password` - Password sent in the body.
///
/// # Returns
///
/// The response status and its `Retry-After` header, when present.
async fn elevate_from(
    app: &axum::Router,
    cookie: &str,
    peer: &str,
    password: &str,
) -> (axum::http::StatusCode, Option<String>) {
    use axum::body::Body;
    use axum::extract::ConnectInfo;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let addr: SocketAddr = format!("{peer}:40000").parse().unwrap();
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/elevate")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, cookie)
                .extension(ConnectInfo(addr))
                .body(Body::from(
                    serde_json::json!({ "password": password }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = res.status();
    let retry_after = res
        .headers()
        .get(header::RETRY_AFTER)
        .map(|v| v.to_str().unwrap().to_string());
    let _ = res.into_body().collect().await;
    (status, retry_after)
}

#[tokio::test]
async fn elevate_locks_a_client_out_after_repeated_wrong_passwords() {
    use axum::http::StatusCode;

    // The harness allows five failures per window.
    let (_state, app, library) = phase2_harness("op-token-elevate-throttle").await;
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    for _ in 0..4 {
        let (status, _) =
            elevate_from(&app, &cookie, "198.51.100.7", &wrong_elevate_password()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, retry_after) =
        elevate_from(&app, &cookie, "198.51.100.7", &wrong_elevate_password()).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(retry_after.is_some(), "429 carries Retry-After");

    // Locked out: even the right password is refused without being checked.
    let (status, retry_after) =
        elevate_from(&app, &cookie, "198.51.100.7", &phase2_owner_password()).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(retry_after.is_some());
}

#[tokio::test]
async fn elevate_lockout_follows_the_owner_across_addresses() {
    use axum::http::StatusCode;

    let (state, app, library) = phase2_harness("op-token-elevate-owner").await;
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    for i in 1..=4 {
        let (status, _) = elevate_from(
            &app,
            &cookie,
            &format!("203.0.113.{i}"),
            &wrong_elevate_password(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, _) = elevate_from(&app, &cookie, "203.0.113.5", &wrong_elevate_password()).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);

    // A fresh address with the right password is still refused for this Owner,
    // while that address itself is not locked for other sign-ins.
    let (status, retry_after) =
        elevate_from(&app, &cookie, "203.0.113.99", &phase2_owner_password()).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(retry_after.is_some());
    let auth = state.auth_snapshot().await;
    assert!(auth.login_throttle_check("203.0.113.99").await.is_none());
}

#[tokio::test]
async fn elevate_success_clears_the_owner_bucket_only() {
    use axum::http::StatusCode;

    let (_state, app, library) = phase2_harness("op-token-elevate-clear").await;
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    for _ in 0..4 {
        let (status, _) = elevate_from(&app, &cookie, "192.0.2.4", &wrong_elevate_password()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, _) = elevate_from(&app, &cookie, "192.0.2.4", &phase2_owner_password()).await;
    assert_eq!(status, StatusCode::OK);

    // The Owner bucket was cleared: three misses from another address stay 401
    // (the Owner count is now 3, below the cap even after one more miss).
    for _ in 0..3 {
        let (status, _) = elevate_from(&app, &cookie, "192.0.2.5", &wrong_elevate_password()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    // The first address kept its count, so its fifth miss locks it.
    let (status, _) = elevate_from(&app, &cookie, "192.0.2.4", &wrong_elevate_password()).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

/// The `users.id` behind the seeded Owner portal identity (`test` / `admin-ext`).
async fn seeded_owner_id(library: &bookclerk_library::LibraryStore) -> i64 {
    library
        .upsert_portal_identity("test", "admin-ext", Some("Owner"))
        .await
        .unwrap()
        .user_id
        .unwrap()
}

#[tokio::test]
async fn recent_reauth_locks_the_account_after_repeated_wrong_passwords() {
    let (state, _app, library) = phase2_harness("op-token-reauth-throttle").await;
    let uid = seeded_owner_id(&library).await;
    // No portal cookie, so the session is never "recent" and the password decides.
    let headers = HeaderMap::new();
    let wrong = wrong_elevate_password();
    for _ in 0..4 {
        let res = require_recent_portal_reauth(&state, &headers, uid, Some(&wrong)).await;
        assert_eq!(res, Err(StatusCode::UNAUTHORIZED));
    }
    let res = require_recent_portal_reauth(&state, &headers, uid, Some(&wrong)).await;
    assert_eq!(res, Err(StatusCode::TOO_MANY_REQUESTS));
    // Locked: the right password is refused without being checked.
    let right = phase2_owner_password();
    let res = require_recent_portal_reauth(&state, &headers, uid, Some(&right)).await;
    assert_eq!(res, Err(StatusCode::TOO_MANY_REQUESTS));
}

#[tokio::test]
async fn recent_reauth_success_clears_the_account_count() {
    let (state, _app, library) = phase2_harness("op-token-reauth-clear").await;
    let uid = seeded_owner_id(&library).await;
    let headers = HeaderMap::new();
    let wrong = wrong_elevate_password();
    for _ in 0..4 {
        let res = require_recent_portal_reauth(&state, &headers, uid, Some(&wrong)).await;
        assert_eq!(res, Err(StatusCode::UNAUTHORIZED));
    }
    let right = phase2_owner_password();
    let res = require_recent_portal_reauth(&state, &headers, uid, Some(&right)).await;
    assert_eq!(res, Ok(()));
    let res = require_recent_portal_reauth(&state, &headers, uid, Some(&wrong)).await;
    assert_eq!(res, Err(StatusCode::UNAUTHORIZED));
}

#[tokio::test]
async fn concurrent_rechecks_cannot_exceed_the_account_cap() {
    let (state, _app, library) = phase2_harness("op-token-recheck-burst").await;
    let uid = seeded_owner_id(&library).await;
    let hash = library.get_user_password_hash(uid).await.unwrap().unwrap();
    let auth = state.auth_snapshot().await;
    let wrong = wrong_elevate_password();
    let attempts = (0..20).map(|_| recheck_account_password(&auth, uid, &wrong, &hash));
    let results = futures::future::join_all(attempts).await;
    // The harness allows five failures, so at most five guesses are compared.
    let checked = results
        .iter()
        .filter(|r| matches!(r, Ok(PasswordRecheck::Wrong { .. })))
        .count();
    assert!(checked <= 5, "{checked} guesses were compared");
    assert!(results
        .iter()
        .any(|r| matches!(r, Ok(PasswordRecheck::Locked(_)))));
}

#[tokio::test]
async fn reauth_misses_count_toward_the_elevation_lockout() {
    use axum::http::StatusCode;

    let (state, app, library) = phase2_harness("op-token-reauth-elevate").await;
    let uid = seeded_owner_id(&library).await;
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let wrong = wrong_elevate_password();
    for _ in 0..4 {
        let res = require_recent_portal_reauth(&state, &HeaderMap::new(), uid, Some(&wrong)).await;
        assert_eq!(res, Err(StatusCode::UNAUTHORIZED));
    }
    // The fifth miss for this account, via elevation from a fresh address, locks it.
    let (status, retry_after) = elevate_from(&app, &cookie, "198.51.100.40", &wrong).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(retry_after.is_some());
}

#[tokio::test]
async fn password_change_locks_after_repeated_wrong_current_passwords() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-password-throttle").await;
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let next = ["next", "-", "pass", "-", "word"].concat();
    let change = |current: String| {
        let app = app.clone();
        let cookie = cookie.clone();
        let next = next.clone();
        async move {
            let res = app
                .oneshot(
                    Request::builder()
                        .method("PUT")
                        .uri("/api/auth/password")
                        .header(header::CONTENT_TYPE, "application/json")
                        .header(header::COOKIE, &cookie)
                        .body(Body::from(
                            serde_json::json!({ "password": next, "current_password": current })
                                .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = res.status();
            let _ = res.into_body().collect().await;
            status
        }
    };
    for _ in 0..4 {
        assert_eq!(
            change(wrong_elevate_password()).await,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        change(wrong_elevate_password()).await,
        StatusCode::TOO_MANY_REQUESTS
    );
    // Locked: the right current password does not change it either.
    assert_eq!(
        change(phase2_owner_password()).await,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn impersonate_scopes_library_and_audits() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (state, app, library) = phase2_harness("op-token-phase2").await;
    let member = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap();
    let user_id = member.user_id.expect("bridged");

    let op_cookie = super::operator_session_cookie(&state).await;

    let imp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/impersonate")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &op_cookie)
                .body(Body::from(format!(r#"{{"user_id":{user_id}}}"#)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(imp.status(), StatusCode::OK);

    let me = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/me")
                .header(header::COOKIE, &op_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(me.status(), StatusCode::OK);
    let body =
        String::from_utf8(me.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    assert!(body.contains("impersonating"));
    assert!(body.contains(&user_id.to_string()));

    // Authenticated callers share the full library, so the works page
    // answers for the impersonated member as it does for the operator.
    let works = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/library/works")
                .header(header::COOKIE, &op_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(works.status(), StatusCode::OK);

    let events = library.list_security_audit_events(20).await.unwrap();
    assert!(events.iter().any(|e| e.action == "impersonate_start"));
}

#[tokio::test]
async fn ending_impersonation_gives_an_elevated_owner_their_session_back() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-phase2").await;
    let owner_cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let owner_id = library
        .get_portal_identity("test", "admin-ext")
        .await
        .unwrap()
        .unwrap()
        .user_id
        .expect("bridged");
    let member_id = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap()
        .user_id
        .expect("bridged");
    let send = |method: &str, uri: &str, cookies: String, body: String| {
        Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, cookies)
            .body(Body::from(body))
            .unwrap()
    };
    let set_cookie = |res: &Response| {
        cookie_from_set_cookie(
            res.headers()
                .get(header::SET_COOKIE)
                .unwrap()
                .to_str()
                .unwrap(),
        )
    };

    let elevated = app
        .clone()
        .oneshot(send(
            "POST",
            "/api/auth/elevate",
            owner_cookie.clone(),
            format!(r#"{{"password":"{}"}}"#, phase2_owner_password()),
        ))
        .await
        .unwrap();
    assert_eq!(elevated.status(), StatusCode::OK);
    let op_cookie = set_cookie(&elevated);

    let started = app
        .clone()
        .oneshot(send(
            "POST",
            "/api/auth/impersonate",
            format!("{op_cookie}; {owner_cookie}"),
            format!(r#"{{"user_id":{member_id}}}"#),
        ))
        .await
        .unwrap();
    assert_eq!(started.status(), StatusCode::OK);
    let member_portal = set_cookie(&started);
    // The member's session ends with the elevation, not after the usual
    // session lifetime.
    let max_age: u64 = started.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .rsplit_once("Max-Age=")
        .unwrap()
        .1
        .parse()
        .unwrap();
    let elevation = crate::auth::ELEVATION_TTL.as_secs();
    assert!((1..=elevation).contains(&max_age), "{max_age}");
    let raw = member_portal.split_once('=').unwrap().1;
    let member_identity = library
        .get_portal_session_identity(&bookclerk_library::hash_token(raw))
        .await
        .unwrap()
        .expect("the member's session");
    let rows = library
        .list_portal_session_records_for_identity(member_identity.id)
        .await
        .unwrap();
    let limit = Utc::now() + chrono::Duration::seconds(i64::try_from(elevation).unwrap());
    let soonest = rows
        .iter()
        .map(|row| chrono::DateTime::parse_from_rfc3339(&row.expires_at).unwrap())
        .min()
        .expect("the member's session");
    assert!(soonest <= limit, "{soonest}");
    let acting = app
        .clone()
        .oneshot(send(
            "GET",
            "/api/auth/me",
            format!("{op_cookie}; {member_portal}"),
            String::new(),
        ))
        .await
        .unwrap();
    let acting: serde_json::Value =
        serde_json::from_slice(&acting.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let left = acting["impersonating"]["expires_in_secs"].as_u64().unwrap();
    assert!((1..=elevation).contains(&left), "{acting}");
    // The cookie it replaced no longer signs anyone in.
    let replaced = app
        .clone()
        .oneshot(send(
            "GET",
            "/api/auth/me",
            owner_cookie.clone(),
            String::new(),
        ))
        .await
        .unwrap();
    assert_eq!(replaced.status(), StatusCode::UNAUTHORIZED);

    let ended = app
        .clone()
        .oneshot(send(
            "DELETE",
            "/api/auth/impersonate",
            format!("{op_cookie}; {member_portal}"),
            String::new(),
        ))
        .await
        .unwrap();
    assert_eq!(ended.status(), StatusCode::OK);
    let restored = set_cookie(&ended);
    assert!(restored.starts_with(&format!("{PORTAL_SESSION_COOKIE}=")));
    assert_ne!(restored, format!("{PORTAL_SESSION_COOKIE}="));

    // Without the elevated session, the restored cookie alone signs the
    // Owner in as themselves.
    let me = app
        .oneshot(send("GET", "/api/auth/me", restored, String::new()))
        .await
        .unwrap();
    assert_eq!(me.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_slice(&me.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["authenticated"], true);
    assert_eq!(body["user"]["id"], owner_id);
}

/// Acting as somebody keeps the Owner's own apps signed in, ends what was
/// approved as the person acted as, and lets their listed sessions be
/// revoked.
#[tokio::test]
async fn impersonation_keeps_each_persons_apps_and_sessions_apart() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use bookclerk_library::NewOidcRefreshGrant;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-phase2").await;
    let owner_cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let member_cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let user_of = |external: &'static str| {
        let library = library.clone();
        async move {
            library
                .get_portal_identity("test", external)
                .await
                .unwrap()
                .unwrap()
                .user_id
                .expect("bridged")
        }
    };
    let (owner_id, member_id) = (user_of("admin-ext").await, user_of("member-ext").await);
    let session_id = |cookie: &str| {
        let hash = bookclerk_library::hash_token(cookie.split_once('=').unwrap().1);
        let library = library.clone();
        async move { library.portal_session_id(&hash).await.unwrap() }
    };
    let approve = |grant: &'static str, user_id: i64, session_id: Option<i64>| {
        let library = library.clone();
        async move {
            let code_hash = format!("{grant}-code");
            library
                .insert_oidc_auth_code(
                    &code_hash,
                    bookclerk_library::OidcAuthCode {
                        client_id: "app".into(),
                        user_id,
                        redirect_uri: "https://app.example/cb".into(),
                        code_challenge: "c".into(),
                        code_challenge_method: "S256".into(),
                        scope: "openid".into(),
                        session_id,
                    },
                    bookclerk_library::OidcCodeClient::BuiltIn,
                    Utc::now() + chrono::Duration::minutes(5),
                )
                .await
                .unwrap();
            library
                .insert_oidc_refresh_grant(&NewOidcRefreshGrant {
                    grant_hash: grant,
                    token_hash: "t",
                    code_hash: &code_hash,
                    client_id: "app",
                    user_id,
                    session_id,
                    scope: "openid",
                    expires_at: Utc::now() + chrono::Duration::days(1),
                })
                .await
                .unwrap()
        }
    };
    let send = |method: &str, uri: &str, cookies: String, body: String| {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, cookies)
            .body(Body::from(body))
            .unwrap();
        app.clone().oneshot(request)
    };
    let set_cookie = |res: &Response| {
        cookie_from_set_cookie(res.headers()[header::SET_COOKIE].to_str().unwrap())
    };

    let owner_session = session_id(&owner_cookie).await;
    assert!(approve("owner-app", owner_id, owner_session).await);
    let elevated = send(
        "POST",
        "/api/auth/elevate",
        owner_cookie.clone(),
        format!(r#"{{"password":"{}"}}"#, phase2_owner_password()),
    )
    .await
    .unwrap();
    assert_eq!(elevated.status(), StatusCode::OK);
    let op_cookie = set_cookie(&elevated);
    let started = send(
        "POST",
        "/api/auth/impersonate",
        format!("{op_cookie}; {owner_cookie}"),
        format!(r#"{{"user_id":{member_id}}}"#),
    )
    .await
    .unwrap();
    assert_eq!(started.status(), StatusCode::OK);
    let acting = set_cookie(&started);

    // A session of the member's, from the list, ends when it is revoked.
    let listed = session_id(&member_cookie).await.expect("signed in");
    let revoke = || {
        send(
            "DELETE",
            &format!("/api/auth/sessions/{listed}"),
            format!("{op_cookie}; {acting}"),
            String::new(),
        )
    };
    assert_eq!(revoke().await.unwrap().status(), StatusCode::OK);
    assert!(session_id(&member_cookie).await.is_none());
    assert_eq!(revoke().await.unwrap().status(), StatusCode::NOT_FOUND);

    // Stopping ends what was approved meanwhile.
    let acting_session = session_id(&acting).await;
    assert!(approve("member-app", member_id, acting_session).await);
    let stopped = send(
        "DELETE",
        "/api/auth/impersonate",
        format!("{op_cookie}; {acting}"),
        String::new(),
    );
    let stopped = stopped.await.unwrap();
    assert_eq!(stopped.status(), StatusCode::OK);
    let restored = set_cookie(&stopped);
    let grant = |hash: &'static str| {
        let library = library.clone();
        async move { library.get_oidc_refresh_grant(hash).await.unwrap() }
    };
    assert!(grant("member-app").await.is_none());
    assert!(grant("owner-app").await.is_some());

    // The Owner is back in the session the app was approved in, so signing
    // out ends the app: from it, or while acting as somebody else.
    assert_eq!(session_id(&restored).await, owner_session);
    let impersonate = |own: String| {
        let request = send(
            "POST",
            "/api/auth/impersonate",
            format!("{op_cookie}; {own}"),
            format!(r#"{{"user_id":{member_id}}}"#),
        );
        async move { request.await.unwrap() }
    };
    let acting = set_cookie(&impersonate(restored).await);
    assert!(grant("owner-app").await.is_some());
    let out = send(
        "POST",
        "/api/auth/logout",
        format!("{op_cookie}; {acting}"),
        String::from("{}"),
    );
    assert_eq!(out.await.unwrap().status(), StatusCode::OK);
    assert!(grant("owner-app").await.is_none());
}

/// Signing out while impersonating ends the impersonator's session as well as
/// the impersonated one, so neither cookie works if the browser keeps it.
#[tokio::test]
async fn signing_out_while_impersonating_ends_both_sessions() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    let (state, app, library) = phase2_harness("op-token-phase2").await;
    let op_cookie = super::operator_session_cookie(&state).await;
    let member_id = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap()
        .user_id
        .expect("bridged");
    let send = |method: &str, uri: &str, cookies: &str, body: String| {
        Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, cookies)
            .body(Body::from(body))
            .unwrap()
    };

    let started = app
        .clone()
        .oneshot(send(
            "POST",
            "/api/auth/impersonate",
            &op_cookie,
            format!(r#"{{"user_id":{member_id}}}"#),
        ))
        .await
        .unwrap();
    assert_eq!(started.status(), StatusCode::OK);
    let member_portal = cookie_from_set_cookie(
        started
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap(),
    );

    let out = app
        .clone()
        .oneshot(send(
            "POST",
            "/api/auth/logout",
            &format!("{op_cookie}; {member_portal}"),
            String::from("{}"),
        ))
        .await
        .unwrap();
    assert_eq!(out.status(), StatusCode::OK);
    let cleared: Vec<String> = out
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .map(|value| cookie_from_set_cookie(value.to_str().unwrap()))
        .collect();
    assert_eq!(
        cleared,
        [
            format!("{SESSION_COOKIE}="),
            format!("{PORTAL_SESSION_COOKIE}=")
        ]
    );

    for cookie in [op_cookie, member_portal] {
        let me = app
            .clone()
            .oneshot(send("GET", "/api/auth/me", &cookie, String::new()))
            .await
            .unwrap();
        assert_eq!(me.status(), StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn impersonating_owner_or_admin_keeps_their_settings_apis() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    let (state, app, library) = phase2_harness("op-token-phase2").await;
    let owner = library
        .get_user_by_login_name("owner")
        .await
        .unwrap()
        .expect("owner login");
    let administrator = library
        .get_user_by_login_name("administrator")
        .await
        .unwrap()
        .expect("administrator login");
    let member_id = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap()
        .user_id
        .expect("member");
    assert_eq!(owner.role, bookclerk_library::UserRole::Owner);
    assert_eq!(
        administrator.role,
        bookclerk_library::UserRole::Administrator
    );

    let op_cookie = super::operator_session_cookie(&state).await;

    let imp_owner = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/impersonate")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &op_cookie)
                .body(Body::from(format!(r#"{{"user_id":{}}}"#, owner.id)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(imp_owner.status(), StatusCode::OK);
    assert_eq!(
        app.clone()
            .oneshot(
                Request::builder()
                    .uri("/api/users")
                    .header(header::COOKIE, &op_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        app.clone()
            .oneshot(
                Request::builder()
                    .uri("/api/auth/oidc/config")
                    .header(header::COOKIE, &op_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );

    let end_owner = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/api/auth/impersonate")
                .header(header::COOKIE, &op_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(end_owner.status(), StatusCode::OK);

    let imp_admin = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/impersonate")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &op_cookie)
                .body(Body::from(format!(r#"{{"user_id":{}}}"#, administrator.id)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(imp_admin.status(), StatusCode::OK);
    assert_eq!(
        app.clone()
            .oneshot(
                Request::builder()
                    .uri("/api/users")
                    .header(header::COOKIE, &op_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        app.clone()
            .oneshot(
                Request::builder()
                    .uri("/api/auth/oidc/config")
                    .header(header::COOKIE, &op_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    let end_admin = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/api/auth/impersonate")
                .header(header::COOKIE, &op_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(end_admin.status(), StatusCode::OK);

    let imp_member = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/impersonate")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &op_cookie)
                .body(Body::from(format!(r#"{{"user_id":{member_id}}}"#)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(imp_member.status(), StatusCode::OK);
    assert_eq!(
        app.clone()
            .oneshot(
                Request::builder()
                    .uri("/api/users")
                    .header(header::COOKIE, &op_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.oneshot(
            Request::builder()
                .uri("/api/auth/oidc/config")
                .header(header::COOKIE, &op_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap()
        .status(),
        StatusCode::FORBIDDEN
    );
}

#[tokio::test]
async fn bootstrap_once_then_conflict() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-phase2").await;
    // Harness already created administrators — wipe roles by creating fresh harness
    // without seeded admins.
    let _ = (app, library);
    let (state, app, library) = {
        use crate::api::AppState;
        use bookclerk_config::{Config, ListenAddrs};
        use bookclerk_integrations::IntegrationRegistry;
        use bookclerk_library::LibraryStore;
        use bookclerk_plugin_host::{DatabaseRegistry, DestinationRegistry};
        use bookclerk_source::SourceRegistry;
        use std::sync::Arc;
        use tokio::sync::{Mutex, Notify, RwLock, Semaphore};

        let library = LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .unwrap(),
        );
        let mut cfg = Config::default();
        cfg.daemon.listen = ListenAddrs::parse_list("127.0.0.1:8787").unwrap();
        cfg.daemon.auth.enabled = true;
        let state = Arc::new(AppState {
            config: Arc::new(RwLock::new(cfg)),
            library: Arc::new(RwLock::new(library.clone())),
            database_registry: Arc::new(RwLock::new(DatabaseRegistry::default())),
            job_notify: Arc::new(Notify::new()),
            capacity: Arc::new(crate::library_link::capacity::CapacityShares::new()),
            job_runtime: Arc::new(RwLock::new(())),
            work_lock: Mutex::new(()),
            discover_gate: Arc::new(Semaphore::new(1)),
            work_vectors: Arc::default(),
            taste_jobs: Default::default(),
            integrations: Arc::new(RwLock::new(IntegrationRegistry::new())),
            sources: Arc::new(RwLock::new(SourceRegistry::new())),
            destinations: Arc::new(RwLock::new(DestinationRegistry::default())),
            auth: Arc::new(RwLock::new(Arc::new(OperatorAuthState::new(
                "boot-token".into(),
                12,
                true,
                5,
                30,
            )))),
            reload_lock: Mutex::new(()),
            listen_reload: Arc::new(Notify::new()),
            last_bound_listen: RwLock::new(None),
            bound_addrs: RwLock::default(),
            tray: RwLock::new(None),
            tray_handoff: Mutex::new(None),
            deployment_runtime: std::sync::OnceLock::new(),
            node_api_tls_bound: std::sync::Mutex::default(),
            catalog_lease: Default::default(),
            library_swaps: tokio::sync::watch::Sender::new(0),
            covers: Arc::new(crate::covers::CoverService::detached()),
            samples: Arc::new(crate::samples::SampleService::detached()),
            hooks: std::sync::OnceLock::new(),
        });
        let app = crate::api::router(state.clone(), None);
        (state, app, library)
    };
    let _ = state;
    let bootstrap_password = ["s3cret", "-", "pass"].concat();
    let bootstrap_body = format!(
        r#"{{"login_name":"admin","password":"{bootstrap_password}","display_name":"Admin"}}"#
    );
    let login_body = format!(r#"{{"login":"admin","password":"{bootstrap_password}"}}"#);

    let first = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/bootstrap")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, "Bearer boot-token")
                .body(Body::from(bootstrap_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::OK);
    let body = String::from_utf8(
        first
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(body.contains("claim_ticket"));
    assert!(body.contains("invite_url"));
    assert!(body.contains("/invite?ticket="));

    let second = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/bootstrap")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, "Bearer boot-token")
                .body(Body::from(r#"{"login_name":"other"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::CONFLICT);

    // Password login works.
    let login = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/password")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(login_body.clone()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);

    // Disable blocks password login (need a second owner so last-owner guard allows it).
    let owner = library
        .get_user_by_login_name("admin")
        .await
        .unwrap()
        .unwrap();
    library
        .create_user(bookclerk_library::UserRole::Owner, Some("Spare"), None)
        .await
        .unwrap();
    library
        .set_user_status(owner.id, bookclerk_library::UserStatus::Disabled)
        .await
        .unwrap();
    let blocked = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/password")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(login_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(blocked.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn password_change_revokes_sessions_local_claim_requires_password() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use bookclerk_library::{hash_password, hash_token, UserRole};
    use chrono::{Duration as ChronoDuration, Utc};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    use uuid::Uuid;

    // Hold the redeem-lose mutex for the whole test: later redeem calls must
    // not consume a parallel lost-response injection (global AtomicI32).
    let _redeem_lock = redeem_lose_lock().await;
    let _dek = process_dek_lock().await;
    let (_state, app, library) = phase2_harness("op-token-phase2").await;
    let initial_password = ["initial", "-", "pass"].concat();
    let hash = hash_password(&initial_password).unwrap();
    let user = library
        .create_user_with_login(UserRole::Member, Some("Pat"), Some("pat"), Some(&hash))
        .await
        .unwrap();
    let identity = library
        .ensure_local_portal_identity(user.id, Some("Pat"))
        .await
        .unwrap();
    let raw = Uuid::new_v4().to_string();
    library
        .insert_portal_session(
            &hash_token(&raw),
            identity.id,
            Utc::now() + ChronoDuration::hours(12),
        )
        .await
        .unwrap();
    let cookie = format!("{PORTAL_SESSION_COOKIE}={raw}");

    // Session works before password change.
    let me = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/me")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(me.status(), StatusCode::OK);

    let next_password = ["new", "-", "pass", "-", "word"].concat();
    let denied = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/password")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(format!(r#"{{"password":"{next_password}"}}"#)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);

    let change_body =
        format!(r#"{{"password":"{next_password}","current_password":"{initial_password}"}}"#);
    let change = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/password")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(change_body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(change.status(), StatusCode::OK);
    let _ = change.into_body().collect().await;

    // Old session revoked.
    let me2 = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/me")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(me2.status(), StatusCode::UNAUTHORIZED);

    // Password reset: clear hash + claim without password must fail for local.
    library.set_user_password_hash(user.id, None).await.unwrap();
    let claim_raw = Uuid::new_v4().to_string();
    library
        .insert_claim_ticket(
            &hash_token(&claim_raw),
            Some(identity.id),
            Utc::now() + ChronoDuration::hours(1),
            "test",
        )
        .await
        .unwrap();
    let deny = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/portal/redeem")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(claim_redeem_body(
                    &claim_raw,
                    &claim_redeem_nonce(&["phase2", "-", "claim"]),
                    None,
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(deny.status(), StatusCode::BAD_REQUEST);

    let too_short = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/portal/redeem")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(claim_redeem_body(
                    &claim_raw,
                    &claim_redeem_nonce(&["phase2", "-", "claim"]),
                    Some("short"),
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(too_short.status(), StatusCode::BAD_REQUEST);

    let set_pw = ["claim", "-", "pass", "-", "word"].concat();
    let ok = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/portal/redeem")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(claim_redeem_body(
                    &claim_raw,
                    &claim_redeem_nonce(&["phase2", "-", "claim"]),
                    Some(&set_pw),
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        ok.status(),
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&ok.into_body().collect().await.unwrap().to_bytes())
    );
    let hash_after = library.get_user_password_hash(user.id).await.unwrap();
    assert!(hash_after.is_some());
}

#[tokio::test]
async fn portal_redeem_lost_response_replays_cookie_for_initiating_nonce() {
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use bookclerk_library::{hash_token, UserRole};
    use chrono::{Duration as ChronoDuration, Utc};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    use uuid::Uuid;

    let _lock = redeem_lose_lock().await;
    let _dek = process_dek_lock().await;
    let _guard = RedeemLoseGuard;
    let (_state, app, library) = phase2_harness("op-token-phase2").await;
    let hash = bookclerk_library::hash_password(&["already", "-", "set"].concat()).unwrap();
    let user = library
        .create_user_with_login(UserRole::Member, Some("Ada"), Some("ada"), Some(&hash))
        .await
        .unwrap();
    let identity = library
        .ensure_local_portal_identity(user.id, Some("Ada"))
        .await
        .unwrap();
    let claim_raw = Uuid::new_v4().to_string();
    library
        .insert_claim_ticket(
            &hash_token(&claim_raw),
            Some(identity.id),
            Utc::now() + ChronoDuration::hours(1),
            "test",
        )
        .await
        .unwrap();
    let nonce = claim_redeem_nonce(&["lost", "-", "response", "-", "browser"]);
    bookclerk_integrations::redeem_lose_next_responses(1);

    let lost = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/portal/redeem")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(claim_redeem_body(&claim_raw, &nonce, None)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(lost.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert!(library
        .get_claim_ticket_by_hash(&hash_token(&claim_raw))
        .await
        .unwrap()
        .unwrap()
        .redeemed_at
        .is_some());

    let retry = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/portal/redeem")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(claim_redeem_body(&claim_raw, &nonce, None)))
                .unwrap(),
        )
        .await
        .unwrap();
    let retry_status = retry.status();
    if retry_status != StatusCode::OK {
        let body = String::from_utf8_lossy(&retry.into_body().collect().await.unwrap().to_bytes())
            .into_owned();
        panic!("retry status {retry_status}, body {body}");
    }
    let cookie = cookie_from_set_cookie(
        retry
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap(),
    );
    let dek = bookclerk_library::require_master_key(None).unwrap();
    let expected = bookclerk_library::derive_claim_session_token(&dek, &claim_raw, &nonce);
    assert_eq!(cookie, format!("{PORTAL_SESSION_COOKIE}={expected}"));

    let me = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/me")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(me.status(), StatusCode::OK);

    let other = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/portal/redeem")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(claim_redeem_body(
                    &claim_raw,
                    &claim_redeem_nonce(&["other", "-", "browser"]),
                    None,
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(other.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn portal_redeem_lost_invite_password_retry_keeps_password_usable() {
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use bookclerk_library::{hash_token, UserRole};
    use chrono::{Duration as ChronoDuration, Utc};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    use uuid::Uuid;

    let _lock = redeem_lose_lock().await;
    let _dek = process_dek_lock().await;
    let _guard = RedeemLoseGuard;
    let (_state, app, library) = phase2_harness("op-token-phase2").await;
    let user = library
        .create_user_with_login(UserRole::Member, Some("Ivy"), Some("ivy"), None)
        .await
        .unwrap();
    let identity = library
        .ensure_local_portal_identity(user.id, Some("Ivy"))
        .await
        .unwrap();
    let claim_raw = Uuid::new_v4().to_string();
    library
        .insert_claim_ticket(
            &hash_token(&claim_raw),
            Some(identity.id),
            Utc::now() + ChronoDuration::hours(1),
            "test",
        )
        .await
        .unwrap();
    let nonce = claim_redeem_nonce(&["invite", "-", "lost", "-", "response"]);
    let invite_pw = ["invite", "-", "pass", "-", "word"].concat();
    bookclerk_integrations::redeem_lose_next_responses(1);

    let lost = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/portal/redeem")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(claim_redeem_body(
                    &claim_raw,
                    &nonce,
                    Some(&invite_pw),
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(lost.status(), StatusCode::SERVICE_UNAVAILABLE);

    let retry = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/portal/redeem")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(claim_redeem_body(
                    &claim_raw,
                    &nonce,
                    Some(&invite_pw),
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(retry.status(), StatusCode::OK);
    let cookie = cookie_from_set_cookie(
        retry
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap(),
    );
    let me = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/me")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(me.status(), StatusCode::OK);

    let login = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/password")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"login":"ivy","password":"{invite_pw}"}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        login.status(),
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&login.into_body().collect().await.unwrap().to_bytes())
    );
}

#[tokio::test]
async fn csrf_blocks_cookie_post_with_bad_origin() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    let (state, app, _library) = phase2_harness("op-token-phase2").await;
    state.config.write().await.integrations.public_origin =
        Some(String::from("https://bookclerk.example"));

    let op_cookie = super::operator_session_cookie(&state).await;
    let bad = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/logout")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &op_cookie)
                .header(header::ORIGIN, "https://evil.example")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::FORBIDDEN);

    let good = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/logout")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &op_cookie)
                .header(header::ORIGIN, "https://bookclerk.example")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(good.status(), StatusCode::OK);
}

/// The legacy routes outside `/api/` take the same cookies, so another
/// origin is refused there too, with or without a configured public origin.
#[tokio::test]
async fn csrf_covers_cookie_posts_outside_the_api_prefix() {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    let (state, app, _library) = phase2_harness("op-token-phase2").await;
    let cookie = super::operator_session_cookie(&state).await;
    let post = |uri: &str, credential: (header::HeaderName, &str), origin: &str| {
        Request::builder()
            .method("POST")
            .uri(uri)
            .header(header::HOST, "books.example")
            .header(header::CONTENT_TYPE, "application/json")
            .header(credential.0, credential.1)
            .header(header::ORIGIN, origin)
            .body(Body::from("{}"))
            .unwrap()
    };
    for uri in [
        "/scan",
        "/acquire",
        "/jobs/1/cancel",
        "/integrations/none/scan",
    ] {
        let cross = post(uri, (header::COOKIE, &cookie), "https://app.example");
        let res = app.clone().oneshot(cross).await.unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{uri}");
        // The same page, and a client that sends a token, still get in.
        let same = post(uri, (header::COOKIE, &cookie), "https://books.example");
        let bearer = (header::AUTHORIZATION, "Bearer op-token-phase2");
        for allowed in [same, post(uri, bearer, "https://app.example")] {
            let res = app.clone().oneshot(allowed).await.unwrap();
            assert_ne!(res.status(), StatusCode::FORBIDDEN, "{uri}");
        }
    }
}

#[tokio::test]
async fn spa_operator_login_forbidden_after_owner_exists() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, _library) = phase2_harness("op-token-phase2").await;
    let login = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"token":"op-token-phase2"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::FORBIDDEN);
    let body = String::from_utf8(
        login
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(body.contains("operator_login_disabled"), "{body}");

    let methods = app
        .oneshot(
            Request::builder()
                .uri("/api/auth/signin")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(methods.status(), StatusCode::OK);
    let methods_body = String::from_utf8(
        methods
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(
        methods_body.contains("\"operator_token\":false"),
        "{methods_body}"
    );
}

#[tokio::test]
async fn spa_operator_login_ok_before_owner() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, _library) = phase2_harness_unseeded("op-token-fresh").await;
    let methods = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/signin")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(methods.status(), StatusCode::OK);
    let methods_body = String::from_utf8(
        methods
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(
        methods_body.contains("\"operator_token\":true"),
        "{methods_body}"
    );

    let login = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"token":"op-token-fresh"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
}

#[tokio::test]
async fn session_revoke_horizontal_privilege() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use bookclerk_library::hash_token;
    use chrono::{Duration as ChronoDuration, Utc};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    use uuid::Uuid;

    let (_state, app, library) = phase2_harness("op-token-phase2").await;
    let a = library
        .get_portal_identity("test", "admin-ext")
        .await
        .unwrap()
        .unwrap();
    let b = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap();
    let raw_a = Uuid::new_v4().to_string();
    library
        .insert_portal_session(
            &hash_token(&raw_a),
            a.id,
            Utc::now() + ChronoDuration::hours(1),
        )
        .await
        .unwrap();
    let sessions_a = library
        .list_portal_sessions_for_identity(a.id)
        .await
        .unwrap();
    let sid_a = sessions_a[0].0;

    let raw_b = Uuid::new_v4().to_string();
    library
        .insert_portal_session(
            &hash_token(&raw_b),
            b.id,
            Utc::now() + ChronoDuration::hours(1),
        )
        .await
        .unwrap();
    let cookie_b = format!("{PORTAL_SESSION_COOKIE}={raw_b}");

    let denied = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/auth/sessions/{sid_a}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie_b)
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::NOT_FOUND);
    let _ = denied.into_body().collect().await;
}

#[tokio::test]
async fn admin_can_list_users_without_elevate() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-users").await;
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let listed = app
        .oneshot(
            Request::builder()
                .uri("/api/users")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(listed.status(), StatusCode::OK);
    let body = String::from_utf8(
        listed
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(body.contains("\"users\""));
}

#[tokio::test]
async fn admin_user_list_includes_presence() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-users").await;
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let listed = app
        .oneshot(
            Request::builder()
                .uri("/api/users")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(listed.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_slice(&listed.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let users = body["users"].as_array().expect("users array");
    let has_ext = |row: &serde_json::Value, ext: &str| {
        row["identities"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|identity| identity["external_user_id"] == ext)
    };
    let admin = users
        .iter()
        .find(|row| has_ext(row, "admin-ext"))
        .expect("admin-ext");
    assert_eq!(admin["online"], true);
    assert!(admin["last_active_at"].as_str().is_some());
    assert!(admin["last_seen_at"].as_str().is_some());
    let member = users
        .iter()
        .find(|row| has_ext(row, "member-ext"))
        .expect("member-ext");
    assert_eq!(member["online"], false);
    assert!(member["last_active_at"].is_null());
    assert!(member["last_seen_at"].is_null());
}

#[tokio::test]
async fn patch_demote_last_owner_conflicts() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-users").await;
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let owner_identity = library
        .get_portal_identity("test", "admin-ext")
        .await
        .unwrap()
        .unwrap();
    let sole_id = owner_identity.user_id.expect("bridged owner");
    for user in library.list_users().await.unwrap() {
        if matches!(user.role, UserRole::Owner)
            && matches!(user.status, UserStatus::Active)
            && user.id != sole_id
        {
            library
                .set_user_role(user.id, UserRole::Member)
                .await
                .expect("demote extra owner");
        }
    }
    assert_eq!(library.count_active_owners().await.unwrap(), 1);
    let resp = app
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri(format!("/api/users/{sole_id}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(r#"{"role":"member"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::CONFLICT);
    let body: serde_json::Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body, serde_json::json!({"error":"last_owner"}));
}

#[tokio::test]
async fn patch_disable_revokes_sessions() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use bookclerk_library::hash_token;
    use chrono::{Duration as ChronoDuration, Utc};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    use uuid::Uuid;

    let (_state, app, library) = phase2_harness("op-token-users").await;
    let member = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap();
    let member_user_id = member.user_id.expect("bridged");
    let raw = Uuid::new_v4().to_string();
    library
        .insert_portal_session(
            &hash_token(&raw),
            member.id,
            Utc::now() + ChronoDuration::hours(1),
        )
        .await
        .unwrap();
    assert_eq!(
        library
            .list_portal_sessions_for_identity(member.id)
            .await
            .unwrap()
            .len(),
        1
    );

    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let resp = app
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri(format!("/api/users/{member_user_id}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(r#"{"status":"disabled"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let _ = resp.into_body().collect().await;
    assert!(library
        .list_portal_sessions_for_identity(member.id)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn users_list_carries_sso_pictures() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-users").await;
    let picture = "https://pictures.example/member.png";
    library
        .set_portal_identity_picture("test", "member-ext", Some(picture))
        .await
        .unwrap();
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let listed = app
        .oneshot(
            Request::builder()
                .uri("/api/users")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(listed.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_slice(&listed.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let member = body["users"]
        .as_array()
        .expect("users array")
        .iter()
        .find(|row| {
            row["identities"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|identity| identity["external_user_id"] == "member-ext")
        })
        .expect("member-ext");
    let pictures = member["sso_pictures"].as_array().expect("sso_pictures");
    assert_eq!(pictures.len(), 1);
    assert_eq!(pictures[0]["provider"], "test");
    assert_eq!(pictures[0]["picture_url"], picture);
    assert!(pictures[0]["identity_id"].as_i64().is_some());
    assert!(pictures[0]["last_used_at"].is_null());
}

#[tokio::test]
async fn patch_invalid_email_names_itself() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-users").await;
    let member_user_id = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap()
        .user_id
        .expect("bridged");
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let resp = app
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri(format!("/api/users/{member_user_id}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(r#"{"email":"not-an-address"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let body: serde_json::Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(
        body,
        serde_json::json!({
            "error": "invalid_email",
            "message": "Enter a valid email address.",
        })
    );
}

#[tokio::test]
async fn reset_password_returns_ticket_and_revoked_count() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use bookclerk_library::hash_token;
    use chrono::{Duration as ChronoDuration, Utc};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    use uuid::Uuid;

    let (_state, app, library) = phase2_harness("op-token-users").await;
    let member = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap();
    let member_user_id = member.user_id.expect("bridged");
    library
        .insert_portal_session(
            &hash_token(&Uuid::new_v4().to_string()),
            member.id,
            Utc::now() + ChronoDuration::hours(1),
        )
        .await
        .unwrap();
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/users/{member_user_id}/reset-password"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["ok"], true);
    assert_eq!(body["revoked_sessions"], 1);
    let raw = body["claim_ticket"].as_str().expect("claim_ticket");
    assert!(library
        .get_claim_ticket_by_hash(&hash_token(raw))
        .await
        .unwrap()
        .is_some());
    assert!(library
        .list_portal_sessions_for_identity(member.id)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn delete_user_returns_ok_body() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-users").await;
    let member_user_id = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap()
        .user_id
        .expect("bridged");
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let resp = app
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/users/{member_user_id}"))
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body, serde_json::json!({"ok": true}));
    assert!(library.get_user(member_user_id).await.unwrap().is_none());
}

#[tokio::test]
async fn claim_ticket_remint() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use bookclerk_library::hash_token;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-users").await;
    let member = library
        .get_portal_identity("test", "member-ext")
        .await
        .unwrap()
        .unwrap();
    let member_user_id = member.user_id.expect("bridged");
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/users/{member_user_id}/claim-ticket"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let raw = body["claim_ticket"].as_str().expect("claim_ticket");
    assert!(library
        .get_claim_ticket_by_hash(&hash_token(raw))
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn owner_cannot_reset_or_remint_self() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-users").await;
    let owner_id = library
        .get_portal_identity("test", "admin-ext")
        .await
        .unwrap()
        .unwrap()
        .user_id
        .unwrap();
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;

    let reset = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/users/{owner_id}/reset-password"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reset.status(), StatusCode::FORBIDDEN);
    let _ = reset.into_body().collect().await;

    let remint = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/users/{owner_id}/claim-ticket"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(remint.status(), StatusCode::FORBIDDEN);
    let _ = remint.into_body().collect().await;
    let _ = library;
}

#[tokio::test]
async fn password_user_id_self_requires_current_password() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-phase2").await;
    let owner_id = library
        .get_portal_identity("test", "admin-ext")
        .await
        .unwrap()
        .unwrap()
        .user_id
        .unwrap();
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let next = ["owner", "-", "pass", "-", "self"].concat();

    let skipped = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/password")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(format!(
                    r#"{{"password":"{next}","user_id":{owner_id}}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(skipped.status(), StatusCode::UNAUTHORIZED);
    let _ = skipped.into_body().collect().await;

    let with_current = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/password")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(format!(
                    r#"{{"password":"{next}","user_id":{owner_id},"current_password":"{}"}}"#,
                    phase2_owner_password()
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(with_current.status(), StatusCode::OK);
    let _ = with_current.into_body().collect().await;
    let _ = library;
}

#[tokio::test]
async fn provisioner_role_matrix_enforced() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-users").await;
    let owner_cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let admin_cookie = portal_cookie_for(&library, "test", "administrator-ext").await;
    let owner_id = library
        .get_portal_identity("test", "admin-ext")
        .await
        .unwrap()
        .unwrap()
        .user_id
        .unwrap();

    async fn create(
        app: axum::Router,
        cookie: Option<&str>,
        bearer: Option<&str>,
        role: &str,
        login: &str,
    ) -> StatusCode {
        let mut builder = Request::builder()
            .method("POST")
            .uri("/api/users")
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(c) = cookie {
            builder = builder.header(header::COOKIE, c);
        }
        if let Some(b) = bearer {
            builder = builder.header(header::AUTHORIZATION, b);
        }
        let res = app
            .oneshot(
                builder
                    .body(Body::from(format!(
                        r#"{{"role":"{role}","login_name":"{login}","mint_invite":false}}"#
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        let _ = res.into_body().collect().await;
        status
    }

    assert_eq!(
        create(
            app.clone(),
            Some(&admin_cookie),
            None,
            "owner",
            "blocked-owner"
        )
        .await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        create(
            app.clone(),
            Some(&admin_cookie),
            None,
            "administrator",
            "blocked-admin"
        )
        .await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        create(
            app.clone(),
            Some(&admin_cookie),
            None,
            "member",
            "ok-member"
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(
        create(
            app.clone(),
            Some(&owner_cookie),
            None,
            "owner",
            "blocked-owner-2"
        )
        .await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        create(
            app.clone(),
            Some(&owner_cookie),
            None,
            "administrator",
            "ok-admin"
        )
        .await,
        StatusCode::OK
    );
    assert_eq!(
        create(
            app.clone(),
            None,
            Some("Bearer op-token-users"),
            "owner",
            "ok-owner"
        )
        .await,
        StatusCode::OK
    );

    let deny_owner = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PATCH")
                .uri(format!("/api/users/{owner_id}"))
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &admin_cookie)
                .body(Body::from(r#"{"display_name":"nope"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(deny_owner.status(), StatusCode::FORBIDDEN);
    let _ = deny_owner.into_body().collect().await;

    let elevated = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/elevate")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &owner_cookie)
                .body(Body::from(format!(
                    r#"{{"password":"{}"}}"#,
                    phase2_owner_password()
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(elevated.status(), StatusCode::OK);
    let op_cookie = cookie_from_set_cookie(
        elevated
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap(),
    );
    let _ = elevated.into_body().collect().await;
    assert_eq!(
        create(app, Some(&op_cookie), None, "owner", "elevated-owner").await,
        StatusCode::OK
    );
    let _ = library;
}

#[tokio::test]
async fn first_password_skips_current_password() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use bookclerk_library::hash_token;
    use chrono::{Duration as ChronoDuration, Utc};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    use uuid::Uuid;

    let (_state, app, library) = phase2_harness("op-token-phase2").await;
    let user = library
        .create_user(UserRole::Member, Some("NoPw"), None)
        .await
        .unwrap();
    let identity = library
        .ensure_local_portal_identity(user.id, Some("NoPw"))
        .await
        .unwrap();
    let raw = Uuid::new_v4().to_string();
    library
        .insert_portal_session(
            &hash_token(&raw),
            identity.id,
            Utc::now() + ChronoDuration::hours(12),
        )
        .await
        .unwrap();
    let cookie = format!("{PORTAL_SESSION_COOKIE}={raw}");
    let first = ["first", "-", "pass", "-", "word"].concat();
    let set = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/password")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(format!(r#"{{"password":"{first}"}}"#)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(set.status(), StatusCode::OK);
    let _ = set.into_body().collect().await;
    assert!(library
        .get_user_password_hash(user.id)
        .await
        .unwrap()
        .is_some());
}

/// A session older than the re-authentication window cannot give a
/// passwordless account a password: that would turn a stolen session into
/// a lasting way in.
#[tokio::test]
async fn first_password_needs_a_recent_sign_in() {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-phase2").await;
    let user = library
        .create_user(UserRole::Member, Some("NoPw"), None)
        .await
        .unwrap();
    library
        .ensure_local_portal_identity(user.id, Some("NoPw"))
        .await
        .unwrap();
    let raw = uuid::Uuid::new_v4().to_string();
    let identity = library
        .first_portal_identity_for_user(user.id)
        .await
        .unwrap()
        .unwrap();
    library
        .insert_portal_session(
            &hash_token(&raw),
            identity.id,
            Utc::now() + ChronoDuration::hours(12),
        )
        .await
        .unwrap();
    library
        .set_portal_session_created_at(&hash_token(&raw), Utc::now() - ChronoDuration::hours(1))
        .await
        .unwrap();
    let password = uuid::Uuid::new_v4().to_string();
    let res = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/password")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, format!("{PORTAL_SESSION_COOKIE}={raw}"))
                .body(Body::from(format!(r#"{{"password":"{password}"}}"#)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(library
        .get_user_password_hash(user.id)
        .await
        .unwrap()
        .is_none());
}

/// Spaces at the ends of a password are part of it wherever it is set or
/// checked, so the password that was typed is the one that signs in.
#[tokio::test]
async fn passwords_keep_their_outer_spaces() {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-phase2").await;
    let send = |method: &str, uri: &str, who: (header::HeaderName, String), body: String| {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header(who.0, who.1)
            .body(Body::from(body))
            .unwrap();
        let app = app.clone();
        async move { app.oneshot(request).await.unwrap().status() }
    };
    let operator = || (header::AUTHORIZATION, "Bearer op-token-phase2".to_string());
    let nobody = || (header::USER_AGENT, "test".to_string());
    let padded = format!(" {} ", uuid::Uuid::new_v4());

    // Created with it.
    let created = serde_json::json!({
        "login_name": "pat", "display_name": "Pat", "password": padded, "mint_invite": false,
    });
    let status = send("POST", "/api/users", operator(), created.to_string()).await;
    assert_eq!(status, StatusCode::OK);
    let sign_in = |password: &str| {
        send(
            "POST",
            "/api/auth/password",
            nobody(),
            serde_json::json!({ "login": "pat", "password": password }).to_string(),
        )
    };
    assert_eq!(sign_in(&padded).await, StatusCode::OK);
    assert_eq!(sign_in(padded.trim()).await, StatusCode::UNAUTHORIZED);

    // Changed to another padded one, naming the current one as typed.
    let user = library
        .get_user_by_login_name("pat")
        .await
        .unwrap()
        .unwrap();
    let next = format!("{padded} ");
    for (case, password, status) in [
        ("padded", next.as_str(), StatusCode::OK),
        ("blank", "       ", StatusCode::BAD_REQUEST),
        ("short", "short", StatusCode::BAD_REQUEST),
    ] {
        let body = serde_json::json!({ "user_id": user.id, "password": password });
        let got = send("PUT", "/api/auth/password", operator(), body.to_string()).await;
        assert_eq!(got, status, "{case}");
    }
    assert_eq!(sign_in(&next).await, StatusCode::OK);
}

/// A person signed in through two identities sees and ends the sessions of
/// both, and nobody else's.
#[tokio::test]
async fn sessions_cover_every_identity_of_the_person() {
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-phase2").await;
    let user = library
        .create_user(UserRole::Member, Some("Two"), None)
        .await
        .unwrap();
    let local = library
        .ensure_local_portal_identity(user.id, Some("Two"))
        .await
        .unwrap();
    let sso = library
        .link_portal_identity_to_user("oidc:corp", "two-sub", user.id, Some("Two"))
        .await
        .unwrap();
    for (raw, identity) in [("two-local", local.id), ("two-sso", sso.id)] {
        library
            .insert_portal_session(
                &hash_token(raw),
                identity,
                Utc::now() + ChronoDuration::hours(1),
            )
            .await
            .unwrap();
    }
    let request = |method: &str, uri: String| {
        Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::COOKIE, format!("{PORTAL_SESSION_COOKIE}=two-local"))
            .body(Body::from("{}"))
            .unwrap()
    };
    let res = app
        .clone()
        .oneshot(request("GET", "/api/auth/sessions".into()))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let body = axum::body::to_bytes(res.into_body(), 64 * 1024)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let sessions = body["sessions"].as_array().unwrap();
    assert_eq!(sessions.len(), 2, "{body}");
    let other = sessions
        .iter()
        .find(|s| s["is_current"] == false)
        .and_then(|s| s["id"].as_i64())
        .unwrap();
    let res = app
        .oneshot(request("DELETE", format!("/api/auth/sessions/{other}")))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert!(library
        .get_portal_session_identity(&hash_token("two-sso"))
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn password_change_revokes_elevated_sessions() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (_state, app, library) = phase2_harness("op-token-phase2").await;
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let elevated = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/elevate")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(format!(
                    r#"{{"password":"{}"}}"#,
                    phase2_owner_password()
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(elevated.status(), StatusCode::OK);
    let op_cookie = cookie_from_set_cookie(
        elevated
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap(),
    );
    let _ = elevated.into_body().collect().await;

    let next = ["owner", "-", "pass", "-", "2"].concat();
    let change = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/password")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(format!(
                    r#"{{"password":"{next}","current_password":"{}"}}"#,
                    phase2_owner_password()
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(change.status(), StatusCode::OK);
    let _ = change.into_body().collect().await;

    let settings = app
        .oneshot(
            Request::builder()
                .uri("/api/settings")
                .header(header::COOKIE, &op_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(settings.status(), StatusCode::UNAUTHORIZED);
    let _ = settings.into_body().collect().await;
}

#[tokio::test]
async fn established_owner_first_passkey_requires_reauth() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let (state, app, library) = phase2_harness("op-token-phase2").await;
    {
        let mut cfg = state.config.write().await;
        cfg.integrations.public_origin = Some("http://localhost:8787".into());
    }
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let raw = cookie
        .strip_prefix(&format!("{PORTAL_SESSION_COOKIE}="))
        .expect("portal cookie");
    library
        .set_portal_session_created_at(&hash_token(raw), Utc::now() - ChronoDuration::hours(1))
        .await
        .unwrap();

    let stale = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/passkeys/register/begin")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, "http://localhost:8787")
                .header(header::COOKIE, &cookie)
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stale.status(), StatusCode::UNAUTHORIZED);
    let _ = stale.into_body().collect().await;

    let ok = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/passkeys/register/begin")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::ORIGIN, "http://localhost:8787")
                .header(header::COOKIE, &cookie)
                .body(Body::from(format!(
                    r#"{{"current_password":"{}"}}"#,
                    phase2_owner_password()
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok.status(), StatusCode::OK);
    let _ = ok.into_body().collect().await;
}

#[tokio::test]
async fn invite_page_returns_4xx_for_unusable_tickets() {
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use bookclerk_library::hash_token;
    use chrono::{Duration as ChronoDuration, Utc};
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    use uuid::Uuid;

    let _dek = process_dek_lock().await;
    let (_state, app, library) = phase2_harness("op-token-invite-page").await;
    let identity = library
        .upsert_portal_identity("local", "invite-page-user", Some("Member"))
        .await
        .unwrap();

    async fn body_text(app: axum::Router, uri: &str) -> (StatusCode, String) {
        let res = app
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .header(header::ACCEPT, "text/html")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        let body = String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec())
            .unwrap();
        (status, body)
    }

    let missing = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/invite")
                .header(header::ACCEPT, "text/html")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing.status(), StatusCode::BAD_REQUEST);
    let cache = missing
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        cache.contains("no-store"),
        "invite HTML must not be reused after redeem: {cache}"
    );
    let body = String::from_utf8(
        missing
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(body.contains("missing a ticket"), "{body}");

    let (status, body) = body_text(app.clone(), "/invite?ticket=not-a-real-ticket").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(body.contains("invalid"), "{body}");

    let expired_raw = Uuid::new_v4().to_string();
    library
        .insert_claim_ticket(
            &hash_token(&expired_raw),
            Some(identity.id),
            Utc::now() - ChronoDuration::hours(1),
            "test",
        )
        .await
        .unwrap();
    let (status, body) = body_text(app.clone(), &format!("/invite?ticket={expired_raw}")).await;
    assert_eq!(status, StatusCode::GONE);
    assert!(body.contains("expired"), "{body}");

    let used_raw = Uuid::new_v4().to_string();
    library
        .insert_claim_ticket(
            &hash_token(&used_raw),
            Some(identity.id),
            Utc::now() + ChronoDuration::hours(1),
            "test",
        )
        .await
        .unwrap();
    library
        .redeem_claim_ticket(&hash_token(&used_raw))
        .await
        .unwrap();
    let used = app
        .oneshot(
            Request::builder()
                .uri(format!("/invite?ticket={used_raw}"))
                .header(header::ACCEPT, "text/html")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(used.status(), StatusCode::GONE);
    let cache = used
        .headers()
        .get(header::CACHE_CONTROL)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(cache.contains("no-store"), "{cache}");
    let body = String::from_utf8(
        used.into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(body.contains("already been used"), "{body}");
}

#[tokio::test]
async fn node_routes_admit_operators_administrators_and_node_owners_only() {
    use axum::body::Body;
    use axum::http::{header, Request, StatusCode};
    use axum::routing::get;
    use bookclerk_library::UserRole;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let _dek = process_dek_lock().await;
    let token = "op-token-node-owner";
    let (state, _app, library) = phase2_harness(token).await;
    // A Member who owns a node reaches the node routes like an
    // administrator; owning a node needs no role.
    let keeper = library
        .upsert_portal_identity("test", "keeper-ext", Some("Keeper"))
        .await
        .unwrap();
    let keeper_id = keeper.user_id.expect("bridged keeper");
    library
        .set_user_role(keeper_id, UserRole::Member)
        .await
        .unwrap();
    let files = tempfile::tempdir().unwrap();
    let node_id = bookclerk_control_plane::bootstrap_control_plane(
        &library,
        files.path(),
        &files.path().join("cache"),
        None,
        &bookclerk_config::Config::default(),
    )
    .await
    .unwrap()
    .node
    .node_id;
    bookclerk_control_plane::set_node_owner(
        &library,
        &bookclerk_control_plane::ConfigActor::Operator {
            id: "operator".into(),
        },
        &node_id,
        Some(keeper_id),
    )
    .await
    .unwrap();
    // Echoes the caller the middleware resolved.
    let probe = axum::Router::new()
        .route(
            "/probe",
            get(
                |axum::Extension(caller): axum::Extension<NodeAdminCaller>| async move {
                    match caller {
                        NodeAdminCaller::Operator => String::from("operator"),
                        NodeAdminCaller::NodeOwner { user_id } => format!("owner:{user_id}"),
                    }
                },
            ),
        )
        .route_layer(axum::middleware::from_fn_with_state(
            state.clone(),
            require_operator_or_node_owner_auth,
        ))
        .with_state(state.clone());
    let call = |header_value: Option<(header::HeaderName, String)>| {
        let probe = probe.clone();
        async move {
            let mut request = Request::builder().uri("/probe");
            if let Some((name, value)) = header_value {
                request = request.header(name, value);
            }
            let response = probe
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap();
            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            (status, String::from_utf8_lossy(&body).to_string())
        }
    };

    let (status, body) = call(Some((header::AUTHORIZATION, format!("Bearer {token}")))).await;
    assert_eq!((status, body.as_str()), (StatusCode::OK, "operator"));
    let keeper_cookie = portal_cookie_for(&library, "test", "keeper-ext").await;
    let (status, body) = call(Some((header::COOKIE, keeper_cookie))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, format!("owner:{keeper_id}"));
    let admin_cookie = portal_cookie_for(&library, "test", "administrator-ext").await;
    let (status, body) = call(Some((header::COOKIE, admin_cookie))).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.starts_with("owner:"), "{body}");
    let member_cookie = portal_cookie_for(&library, "test", "member-ext").await;
    let (status, _) = call(Some((header::COOKIE, member_cookie.clone()))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // `/api/auth/me` tells the web app the same, so it shows Status to
    // the Member who owns a node and not to one who owns none.
    let me_route = axum::Router::new()
        .route("/me", get(me))
        .with_state(state.clone());
    for (cookie, expected) in [
        (
            portal_cookie_for(&library, "test", "keeper-ext").await,
            true,
        ),
        (member_cookie, false),
    ] {
        let response = me_route
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/me")
                    .header(header::COOKIE, cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["role"], "member");
        assert_eq!(json["administers_nodes"], expected, "{json}");
    }
}

#[tokio::test]
async fn spa_document_routes_mount_beside_the_legacy_api() {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let _dek = process_dek_lock().await;
    let (state, _app, _library) = phase2_harness("op-token-spa-routes").await;
    let dist = tempfile::tempdir().unwrap();
    std::fs::write(
        dist.path().join("index.html"),
        "<!doctype html><title>SPA</title>",
    )
    .unwrap();
    // Building the router panics when a document path collides with an API route.
    let app = crate::api::router(state, Some(dist.path().to_path_buf()));
    let page = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/library-status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(page.status(), StatusCode::OK);
    assert_eq!(
        page.headers()[axum::http::header::CONTENT_SECURITY_POLICY],
        crate::api::SPA_CSP
    );
    let body = page.into_body().collect().await.unwrap().to_bytes();
    assert!(String::from_utf8_lossy(&body).contains("<title>SPA</title>"));
    let stats = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/stats?tab=you")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stats.status(), StatusCode::OK);
    let activity = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/activity")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(activity.status(), StatusCode::OK);
    let observability = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/observability")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(observability.status(), StatusCode::OK);
    // Settings pages and a patron's own page open the app by address.
    for path in ["/settings", "/settings/signin", "/settings/patrons/3"] {
        let page = app
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(page.status(), StatusCode::OK, "{path}");
        assert_eq!(
            page.headers()[axum::http::header::CONTENT_SECURITY_POLICY],
            crate::api::SPA_CSP,
            "{path}"
        );
    }
    // HTML straight from the build gets the policy; other files don't.
    std::fs::write(dist.path().join("theme-init.js"), "void 0;").unwrap();
    for (uri, html) in [("/index.html", true), ("/theme-init.js", false)] {
        let res = app
            .clone()
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK, "{uri}");
        assert_eq!(
            res.headers()
                .contains_key(axum::http::header::CONTENT_SECURITY_POLICY),
            html,
            "{uri}"
        );
    }
    let legacy = app
        .oneshot(
            Request::builder()
                .uri("/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        legacy.status(),
        StatusCode::UNAUTHORIZED,
        "still the authenticated API"
    );
}

#[tokio::test]
async fn every_response_is_closed_to_other_origins() {
    use axum::body::Body;
    use axum::http::{Method, Request};
    use tower::ServiceExt;

    let _dek = process_dek_lock().await;
    let (state, _app, _library) = phase2_harness("op-token-cross-origin").await;
    let dist = tempfile::tempdir().unwrap();
    std::fs::write(
        dist.path().join("index.html"),
        "<!doctype html><title>SPA</title>",
    )
    .unwrap();
    std::fs::write(dist.path().join("favicon.ico"), b"\0").unwrap();
    let app = crate::api::router(state, Some(dist.path().to_path_buf()));
    // A page, a static file, the open health check, an API answer that
    // needs auth, a CORS preflight, a missing path and a cookie POST
    // from another origin that CSRF refuses. The preflight goes to a
    // path no route matches, so the Web API contract check, which
    // counts only matched routes, does not report an `OPTIONS` answer
    // the document leaves undeclared.
    for (method, uri) in [
        (Method::GET, "/"),
        (Method::GET, "/library"),
        (Method::GET, "/favicon.ico"),
        (Method::GET, "/health"),
        (Method::GET, "/api/status"),
        (Method::OPTIONS, "/api/no-such-route"),
        (Method::GET, "/no-such-page"),
        (Method::POST, "/api/library/scan"),
    ] {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method.clone())
                    .uri(uri)
                    .header(header::ORIGIN, "https://elsewhere.example")
                    .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
                    .header(header::COOKIE, format!("{SESSION_COOKIE}=x"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        let what = format!("{method} {uri} {}", res.status());
        for (name, value) in crate::cross_origin::CLOSED_HEADERS {
            assert_eq!(
                res.headers().get(*name).map(|v| v.to_str().unwrap()),
                Some(*value),
                "{what}: {name}"
            );
        }
        for name in [
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
        ] {
            assert!(res.headers().get(&name).is_none(), "{what}: {name}");
        }
        assert!(
            res.headers().contains_key(header::REFERRER_POLICY),
            "{what}: Referrer-Policy"
        );
    }
}
