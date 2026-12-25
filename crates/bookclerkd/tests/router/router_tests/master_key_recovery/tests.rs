//! Tests of the recovery-copy routes, through the router.

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use tower::ServiceExt;

use bookclerk_library::{RecoveryCopyChoice, RecoveryCopyState};

use super::{status_from, MasterKeyStore, RecoveryCopyAnswer, RecoveryCopyNeeds};
use crate::auth::tests::{phase2_harness, portal_cookie_for};

/// Who sends a request: the operator's Bearer token, or a session cookie.
enum Caller<'a> {
    /// `Authorization: Bearer <token>`.
    Operator(&'a str),
    /// `Cookie: <cookie>`.
    Cookie(&'a str),
}

/// Sends `method uri` as `caller` from this computer (a direct loopback
/// connection) with a JSON `body`; returns the status, the headers and the
/// raw body.
async fn send(
    app: &axum::Router,
    caller: Caller<'_>,
    method: &str,
    uri: &str,
    body: &str,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    send_from(app, "127.0.0.1:50000", &[], caller, method, uri, body).await
}

/// [`send`] over a connection from `peer`, with `extra` headers.
async fn send_from(
    app: &axum::Router,
    peer: &str,
    extra: &[(&str, &str)],
    caller: Caller<'_>,
    method: &str,
    uri: &str,
    body: &str,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let peer: std::net::SocketAddr = peer.parse().expect("peer");
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .extension(axum::extract::ConnectInfo(peer))
        .header(header::HOST, "localhost:8787")
        .header(header::CONTENT_TYPE, "application/json");
    for (name, value) in extra {
        request = request.header(*name, *value);
    }
    let request = match caller {
        Caller::Operator(token) => request.header(header::AUTHORIZATION, format!("Bearer {token}")),
        Caller::Cookie(cookie) => request.header(header::COOKIE, cookie),
    };
    let response = app
        .clone()
        .oneshot(request.body(Body::from(body.to_string())).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes()
        .to_vec();
    (status, headers, bytes)
}

/// Decodes a JSON body.
fn json(bytes: &[u8]) -> serde_json::Value {
    serde_json::from_slice(bytes).unwrap_or(serde_json::Value::Null)
}

/// Points the harness at `files_dir`, holding the process's key in
/// `master.key` unwrapped, as a running install would.
async fn use_files_dir(state: &crate::api::AppState, files_dir: &std::path::Path) {
    let key = bookclerk_library::require_master_key(None).expect("process key");
    let file = bookclerk_library::encode_master_key_file(key.as_bytes(), None).expect("encode");
    std::fs::write(bookclerk_library::master_key_path(files_dir), &*file).expect("write key");
    let loaded =
        bookclerk_config::Config::load(Some(files_dir.to_path_buf()), None).expect("config");
    state.config.write().await.paths = loaded.paths;
}

#[tokio::test]
async fn the_operator_saves_a_recovery_copy_and_records_it() {
    const TOKEN: &str = "op-token-recovery-copy";
    let (state, app, _library) = phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().expect("files dir");
    use_files_dir(&state, files.path()).await;
    let op = || Caller::Operator(TOKEN);

    let (status, _, body) = send(&app, op(), "GET", "/api/config/master-key", "").await;
    assert_eq!(status, StatusCode::OK);
    let body = json(&body);
    assert_eq!(body["store"], "file");
    assert_eq!(body["recovery_copy"], "unrecorded");
    assert_eq!(body["needs_recovery_copy"], false);
    assert!(body.get("recorded_at").is_none());

    let (status, _, body) = send(
        &app,
        op(),
        "POST",
        "/api/config/master-key/recovery-copy",
        r#"{"password": "  short  "}"#,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(json(&body)["error"], "password_too_short");

    let password = "correct horse battery";
    let (status, headers, copy) = send(
        &app,
        op(),
        "POST",
        "/api/config/master-key/recovery-copy",
        &format!(r#"{{"password": "{password}"}}"#),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers[header::CONTENT_TYPE], "application/octet-stream");
    assert_eq!(
        headers[header::CONTENT_DISPOSITION],
        "attachment; filename=\"bookclerk-recovery-key.bck\""
    );
    assert_eq!(headers[header::CACHE_CONTROL], "no-store");
    assert!(copy.starts_with(b"BCK2"));

    // The copy restores the same key on another install.
    let elsewhere = tempfile::tempdir().expect("other files dir");
    let restored =
        bookclerk_library::import_master_key(elsewhere.path(), &copy, Some(password), None)
            .expect("import");
    let ours = bookclerk_library::master_key_fingerprint(
        &bookclerk_library::require_master_key(None).expect("process key"),
    );
    assert_eq!(restored, ours);

    // Making a copy records nothing; the web app says when it was saved.
    let (_, _, body) = send(&app, op(), "GET", "/api/config/master-key", "").await;
    assert_eq!(json(&body)["recovery_copy"], "unrecorded");
    let (status, _, body) = send(
        &app,
        op(),
        "PUT",
        "/api/config/master-key/recovery-copy/state",
        r#"{"state": "skipped"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let body = json(&body);
    assert_eq!(body["recovery_copy"], "skipped");
    assert!(body["recorded_at"].is_string());
    let (status, _, body) = send(
        &app,
        op(),
        "PUT",
        "/api/config/master-key/recovery-copy/state",
        r#"{"state": "saved"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json(&body)["recovery_copy"], "saved");
    let (_, _, body) = send(&app, op(), "GET", "/api/config/master-key", "").await;
    assert_eq!(json(&body)["recovery_copy"], "saved");
}

#[tokio::test]
async fn an_owner_reads_the_status_and_only_the_operator_reaches_the_key() {
    const TOKEN: &str = "op-token-recovery-owner";
    let (state, app, library) = phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().expect("files dir");
    use_files_dir(&state, files.path()).await;
    let owner = portal_cookie_for(&library, "test", "admin-ext").await;
    // An Owner reads the status, so the web app can say to elevate.
    let (status, _, bytes) = send(
        &app,
        Caller::Cookie(&owner),
        "GET",
        "/api/config/master-key",
        "",
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json(&bytes)["store"], "file");
    for (method, uri, body) in [
        (
            "POST",
            "/api/config/master-key/recovery-copy",
            r#"{"password": "correct horse battery"}"#,
        ),
        (
            "PUT",
            "/api/config/master-key/recovery-copy/state",
            r#"{"state": "saved"}"#,
        ),
    ] {
        let (status, _, bytes) = send(&app, Caller::Cookie(&owner), method, uri, body).await;
        assert!(
            status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN,
            "{method} {uri}: {status}"
        );
        assert!(!bytes.starts_with(b"BCK"), "{method} {uri} answered a key");
    }
    assert_eq!(
        bookclerk_library::recovery_copy_state(
            files.path(),
            &bookclerk_library::require_master_key(None).expect("process key"),
        ),
        RecoveryCopyState::Unrecorded
    );
}

#[tokio::test]
async fn a_missing_key_file_is_reported() {
    const TOKEN: &str = "op-token-recovery-missing";
    let (state, app, _library) = phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().expect("files dir");
    use_files_dir(&state, files.path()).await;
    std::fs::remove_file(bookclerk_library::master_key_path(files.path())).expect("remove");
    let op = || Caller::Operator(TOKEN);

    let (status, _, body) = send(&app, op(), "GET", "/api/config/master-key", "").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(json(&body)["error"], "master_key_failed");

    let (status, _, body) = send(
        &app,
        op(),
        "POST",
        "/api/config/master-key/recovery-copy",
        r#"{"password": "correct horse battery"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(json(&body)["error"], "master_key_failed");

    // Nothing is recorded for a key the install doesn't have.
    let (status, _, body) = send(
        &app,
        op(),
        "PUT",
        "/api/config/master-key/recovery-copy/state",
        r#"{"state": "skipped"}"#,
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(json(&body)["error"], "master_key_failed");
    assert!(!bookclerk_library::recovery_record_path(files.path()).exists());
}

/// The route that answers a recovery copy.
const COPY: &str = "/api/config/master-key/recovery-copy";

#[tokio::test]
async fn the_operator_token_copies_the_key_only_on_the_computer_that_holds_it() {
    const TOKEN: &str = "op-token-recovery-elsewhere";
    let (state, app, _library) = phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().expect("files dir");
    use_files_dir(&state, files.path()).await;
    let ask = r#"{"password": "correct horse battery"}"#;
    let elsewhere: [(&str, &[(&str, &str)]); 2] = [
        ("192.0.2.7:50000", &[]),
        // A proxy on this computer relays someone else's request.
        ("127.0.0.1:50000", &[("x-forwarded-for", "192.0.2.7")]),
    ];
    for (peer, extra) in elsewhere {
        let op = || Caller::Operator(TOKEN);
        let (status, _, body) = send_from(&app, peer, extra, op(), "POST", COPY, ask).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{peer} {extra:?}");
        assert_eq!(json(&body)["error"], "recovery_copy_not_here");
        let uri = "/api/config/master-key";
        let (status, _, body) = send_from(&app, peer, extra, op(), "GET", uri, "").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json(&body)["recovery_copy_needs"], "this_computer");
    }
    // A proxy that rewrites `Host` and adds nothing looks like a local
    // browser, so none counts once the configuration names a proxy.
    state.config.write().await.integrations.public_origin = Some("https://books.example".into());
    let direct = send_from(
        &app,
        "127.0.0.1:50000",
        &[],
        Caller::Operator(TOKEN),
        "POST",
        COPY,
        ask,
    );
    let (status, _, body) = direct.await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(json(&body)["error"], "recovery_copy_not_here");
    // The desktop window has no peer address; it is this computer.
    let request = Request::post(COPY)
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(ask))
        .expect("request");
    let answer = bookclerkd_core::embedded::as_window(app.clone().oneshot(request)).await;
    assert_eq!(answer.expect("response").status(), StatusCode::OK);
}

#[tokio::test]
async fn a_password_wrapped_key_needs_that_password_too() {
    const TOKEN: &str = "op-token-recovery-wrapped";
    let (state, app, _library) = phase2_harness(TOKEN).await;
    let files = tempfile::tempdir().expect("files dir");
    use_files_dir(&state, files.path()).await;
    // Made at run time, so no scanner reads it as a credential in the code.
    let in_use = format!("wrap-{}", uuid::Uuid::new_v4());
    let key = bookclerk_library::require_master_key(None).expect("process key");
    let file =
        bookclerk_library::encode_master_key_file(key.as_bytes(), Some(&in_use)).expect("encode");
    std::fs::write(bookclerk_library::master_key_path(files.path()), &*file).expect("write key");
    state.config.write().await.auth.password = Some(in_use.clone());

    let op = || Caller::Operator(TOKEN);
    let (_, _, body) = send(&app, op(), "GET", "/api/config/master-key", "").await;
    assert_eq!(json(&body)["recovery_copy_needs"], "auth_password");
    let ask = |auth: Option<&str>| {
        serde_json::json!({ "password": "correct horse battery", "auth_password": auth })
            .to_string()
    };
    let (status, _, body) = send(&app, op(), "POST", COPY, &ask(None)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(json(&body)["error"], "auth_password_required");
    let (status, _, body) = send(&app, op(), "POST", COPY, &ask(Some("not it"))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(json(&body)["error"], "auth_password_wrong");
    // With it, the copy is made from anywhere.
    let (status, _, copy) = send_from(
        &app,
        "192.0.2.7:50000",
        &[],
        op(),
        "POST",
        COPY,
        &ask(Some(&in_use)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(copy.starts_with(b"BCK2"));

    // Guessing it locks the route, for the right password too.
    let mut last = StatusCode::OK;
    for _ in 0..20 {
        last = send(&app, op(), "POST", COPY, &ask(Some("not it"))).await.0;
        if last == StatusCode::TOO_MANY_REQUESTS {
            break;
        }
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
    let (status, _, _) = send(&app, op(), "POST", COPY, &ask(Some(&in_use))).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

#[test]
fn what_a_copy_needs_follows_the_store_and_the_caller() {
    use MasterKeyStore::{File, Keychain, PasswordFile, SystemdCreds};
    for here in [true, false] {
        assert_eq!(
            RecoveryCopyNeeds::of(PasswordFile, here),
            RecoveryCopyNeeds::AuthPassword
        );
    }
    for store in [File, Keychain, SystemdCreds] {
        assert_eq!(
            RecoveryCopyNeeds::of(store, true),
            RecoveryCopyNeeds::Nothing
        );
        assert_eq!(
            RecoveryCopyNeeds::of(store, false),
            RecoveryCopyNeeds::ThisComputer
        );
    }
}

#[test]
fn a_keychain_key_asks_for_a_copy_until_one_is_saved() {
    let unrecorded = status_from(
        MasterKeyStore::Keychain,
        RecoveryCopyState::Unrecorded,
        true,
    );
    assert!(unrecorded.needs_recovery_copy);
    assert_eq!(unrecorded.recovery_copy, RecoveryCopyAnswer::Unrecorded);

    let skipped = status_from(
        MasterKeyStore::Keychain,
        RecoveryCopyState::Recorded {
            choice: RecoveryCopyChoice::Skipped,
            recorded_at: 1_795_000_000,
        },
        true,
    );
    assert!(skipped.needs_recovery_copy);
    assert_eq!(skipped.recovery_copy, RecoveryCopyAnswer::Skipped);
    assert!(skipped.recorded_at.is_some());

    let saved = status_from(
        MasterKeyStore::Keychain,
        RecoveryCopyState::Recorded {
            choice: RecoveryCopyChoice::Saved,
            recorded_at: 1_795_000_000,
        },
        true,
    );
    assert!(!saved.needs_recovery_copy);

    // A sealed credential isn't in backups of the files directory either.
    assert!(
        status_from(
            MasterKeyStore::SystemdCreds,
            RecoveryCopyState::Unrecorded,
            true
        )
        .needs_recovery_copy
    );

    // A key in a file is backed up with the files directory.
    for store in [MasterKeyStore::File, MasterKeyStore::PasswordFile] {
        assert!(!status_from(store, RecoveryCopyState::Unrecorded, true).needs_recovery_copy);
    }
}
