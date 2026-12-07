//! Tests for the local wake route.

use std::net::SocketAddr;
use std::time::Duration;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Request, StatusCode};
use bookclerk_library::commit_signal::{self, CommitTopic};
use tower::ServiceExt;

/// The operator token the harness stores.
const TOKEN: &str = "op-token-local-wake";

/// A wake request from `peer`, with `bearer` when given.
fn wake(peer: SocketAddr, bearer: Option<&str>, body: &str) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri("/api/local/wake")
        .header(header::HOST, "localhost:8787")
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(token) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let mut req = builder.body(Body::from(body.to_owned())).unwrap();
    req.extensions_mut().insert(ConnectInfo(peer));
    req
}

/// A loopback TCP peer, as the CLI connects from.
fn loopback() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 50123))
}

#[tokio::test]
async fn an_operator_wake_signals_its_topics() {
    let (_state, app, _library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let mut jobs = commit_signal::subscribe(CommitTopic::Jobs);
    let res = app
        .oneshot(wake(
            loopback(),
            Some(TOKEN),
            r#"{"topics":["jobs","jobs"]}"#,
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    tokio::time::timeout(Duration::from_secs(5), jobs.changed())
        .await
        .expect("the jobs topic was signalled");
}

#[tokio::test]
async fn a_wake_without_the_operator_token_is_refused() {
    let (_state, app, _library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let res = app
        .clone()
        .oneshot(wake(loopback(), None, r#"{"topics":["jobs"]}"#))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    let res = app
        .oneshot(wake(
            loopback(),
            Some("not-the-token"),
            r#"{"topics":["jobs"]}"#,
        ))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_wake_from_off_the_machine_or_through_a_proxy_is_refused() {
    let (_state, app, _library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let remote = SocketAddr::from(([192, 0, 2, 7], 50123));
    let res = app
        .clone()
        .oneshot(wake(remote, Some(TOKEN), r#"{"topics":["jobs"]}"#))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);

    let mut proxied = wake(loopback(), Some(TOKEN), r#"{"topics":["jobs"]}"#);
    proxied
        .headers_mut()
        .insert("x-forwarded-for", "203.0.113.9".parse().unwrap());
    let res = app.oneshot(proxied).await.unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn an_unauthenticated_body_is_never_parsed() {
    let (_state, app, _library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let res = app
        .oneshot(wake(loopback(), None, "not json"))
        .await
        .unwrap();
    // The token check answers before the body is read.
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn an_unknown_topic_is_rejected() {
    let (_state, app, _library) = crate::auth::tests::phase2_harness(TOKEN).await;
    let res = app
        .clone()
        .oneshot(wake(loopback(), Some(TOKEN), r#"{"topics":["users"]}"#))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let res = app
        .oneshot(wake(loopback(), Some(TOKEN), r#"{"topics":[]}"#))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
}

/// Replaces the harness's operator auth with one that is `enabled` and
/// locks a client out after `max_failures` wrong tokens.
async fn set_auth(state: &crate::api::AppState, enabled: bool, max_failures: u32) {
    *state.auth.write().await = std::sync::Arc::new(crate::auth::OperatorAuthState::new(
        TOKEN.to_owned(),
        12,
        enabled,
        max_failures,
        60,
    ));
}

#[tokio::test]
async fn with_operator_auth_off_a_loopback_wake_needs_no_token() {
    let (state, app, _library) = crate::auth::tests::phase2_harness(TOKEN).await;
    set_auth(&state, false, 5).await;
    let mut control = commit_signal::subscribe(CommitTopic::Control);
    let res = app
        .clone()
        .oneshot(wake(loopback(), None, r#"{"topics":["control"]}"#))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::NO_CONTENT);
    tokio::time::timeout(Duration::from_secs(5), control.changed())
        .await
        .expect("the control topic was signalled");
    // Loopback is still required.
    let remote = SocketAddr::from(([192, 0, 2, 7], 50123));
    let res = app
        .oneshot(wake(remote, None, r#"{"topics":["control"]}"#))
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn wrong_tokens_lock_the_client_out() {
    let (state, app, _library) = crate::auth::tests::phase2_harness(TOKEN).await;
    set_auth(&state, true, 2).await;
    let body = r#"{"topics":["jobs"]}"#;
    let first = app
        .clone()
        .oneshot(wake(loopback(), Some("wrong"), body))
        .await
        .unwrap();
    assert_eq!(first.status(), StatusCode::UNAUTHORIZED);
    // The failure that reaches the limit answers 429 itself.
    let second = app
        .clone()
        .oneshot(wake(loopback(), Some("wrong"), body))
        .await
        .unwrap();
    assert_eq!(second.status(), StatusCode::TOO_MANY_REQUESTS);
    // A locked-out client is refused even with the right token.
    let locked = app
        .oneshot(wake(loopback(), Some(TOKEN), body))
        .await
        .unwrap();
    assert_eq!(locked.status(), StatusCode::TOO_MANY_REQUESTS);
}
