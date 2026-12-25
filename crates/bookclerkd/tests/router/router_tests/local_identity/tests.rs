//! Tests for the local identity route.

use std::net::SocketAddr;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{header, Request, StatusCode};
use bookclerk_library::local_identity::{is_local_identity, IdentityChallenge};
use bookclerkd_core::node_transport::LocalAddr;
use http_body_util::BodyExt;
use tower::ServiceExt;

/// A challenge from `peer` that reached the daemon at `local`.
fn challenge(peer: SocketAddr, local: Option<SocketAddr>, challenge: &str) -> Request<Body> {
    let body = serde_json::json!({ "challenge": challenge }).to_string();
    let mut request = Request::builder()
        .method("POST")
        .uri("/api/local/identity")
        .header(header::HOST, "127.0.0.1:8787")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(peer));
    if let Some(local) = local {
        request.extensions_mut().insert(LocalAddr(local));
    }
    request
}

/// Points the harness at `files`, where its node identity is read.
async fn use_files_dir(state: &crate::api::AppState, files: &std::path::Path) {
    let mut config = state.config.write().await;
    config.paths = Some(bookclerk_config::Paths::from_files_dir(files.to_path_buf()));
}

/// The daemon's address, and a program's on the same computer.
fn addresses() -> (SocketAddr, SocketAddr) {
    (
        SocketAddr::from(([127, 0, 0, 1], 8787)),
        SocketAddr::from(([127, 0, 0, 1], 50123)),
    )
}

#[tokio::test]
async fn the_daemon_proves_itself_at_the_address_it_was_reached_at() {
    let _dek = bookclerkd_core::test_support::process_dek_lock().await;
    let (state, app, _library) = crate::auth::tests::phase2_harness("op-token-identity").await;
    let files = tempfile::tempdir().unwrap();
    use_files_dir(&state, files.path()).await;
    let node = bookclerk_control_plane::load_or_create_node_identity(files.path())
        .unwrap()
        .node_id;
    let (daemon, program) = addresses();
    let asked = IdentityChallenge::random();
    let answer = app
        .oneshot(challenge(program, Some(daemon), &asked.to_hex()))
        .await
        .unwrap();
    assert_eq!(answer.status(), StatusCode::OK);
    let answer = answer.into_body().collect().await.unwrap().to_bytes();
    let key = bookclerk_library::require_master_key(None).unwrap();
    assert!(is_local_identity(&key, &node, &asked, daemon, &answer));
    let other = SocketAddr::from(([127, 0, 0, 1], 8788));
    assert!(!is_local_identity(&key, &node, &asked, other, &answer));
}

#[tokio::test]
async fn only_a_direct_local_challenge_is_answered() {
    let (state, app, _library) = crate::auth::tests::phase2_harness("op-token-identity").await;
    let files = tempfile::tempdir().unwrap();
    use_files_dir(&state, files.path()).await;
    let (daemon, program) = addresses();
    let hex = IdentityChallenge::random().to_hex();
    let status = |request: Request<Body>| {
        let app = app.clone();
        async move { app.oneshot(request).await.unwrap().status() }
    };
    let remote = SocketAddr::from(([192, 0, 2, 7], 50123));
    assert_eq!(
        status(challenge(remote, Some(daemon), &hex)).await,
        StatusCode::FORBIDDEN
    );
    let mut proxied = challenge(program, Some(daemon), &hex);
    proxied
        .headers_mut()
        .insert("x-forwarded-for", "192.0.2.7".parse().unwrap());
    assert_eq!(status(proxied).await, StatusCode::FORBIDDEN);
    // The desktop window's in-process requests have no address.
    assert_eq!(
        status(challenge(program, None, &hex)).await,
        StatusCode::FORBIDDEN
    );
    for malformed in ["", "00", &hex.to_uppercase()] {
        // Hex of only digits reads the same in upper case.
        if malformed == hex {
            continue;
        }
        assert_eq!(
            status(challenge(program, Some(daemon), malformed)).await,
            StatusCode::BAD_REQUEST,
            "{malformed}"
        );
    }
}
