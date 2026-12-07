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
