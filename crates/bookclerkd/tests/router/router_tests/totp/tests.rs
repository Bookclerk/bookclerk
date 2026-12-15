use super::*;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

use crate::auth::tests::{phase2_harness, phase2_owner_password};

/// Collects status plus JSON from an axum response.
async fn json_of(res: axum::http::Response<Body>) -> (StatusCode, Value) {
    let status = res.status();
    let bytes = res.into_body().collect().await.unwrap().to_bytes();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

/// Six-digit code for the pending/primary secret (issuer Bookclerk).
fn totp_code(secret_b32: &str, account: &str) -> String {
    totp_from_secret(secret_b32, account)
        .expect("totp")
        .generate_current()
        .to_string()
}

/// Password login after TOTP enroll returns an MFA challenge, then a session.
#[tokio::test]
async fn totp_enroll_then_password_login_challenge() {
    let (_state, app, _library) = phase2_harness("op-token-totp").await;
    let password = phase2_owner_password();
    let login_body = format!(r#"{{"login":"owner","password":"{password}"}}"#);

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
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .expect("session cookie")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let _ = login.into_body().collect().await;

    let begin = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/totp/enroll/begin")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    let (begin_status, begin_body) = json_of(begin).await;
    assert_eq!(begin_status, StatusCode::OK);
    let secret = begin_body["secret"].as_str().expect("secret");
    assert!(begin_body["otpauth_url"]
        .as_str()
        .unwrap()
        .contains("otpauth://"));
    assert!(begin_body["qr_svg"].as_str().unwrap().contains("<svg"));
    let code = totp_code(secret, "owner");

    let finish = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/totp/enroll/finish")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(format!(r#"{{"code":"{code}"}}"#)))
                .unwrap(),
        )
        .await
        .unwrap();
    let (finish_status, finish_body) = json_of(finish).await;
    assert_eq!(finish_status, StatusCode::OK);
    assert_eq!(finish_body["ok"], true);
    // The first second factor brings ten recovery codes, shown once.
    let codes = finish_body["recovery_codes"].as_array().expect("codes");
    assert_eq!(codes.len(), 10);
    assert!(codes
        .iter()
        .all(|c| c.as_str().is_some_and(|c| c.len() == 19)));

    let challenged = app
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
    let (challenged_status, challenged_body) = json_of(challenged).await;
    assert_eq!(challenged_status, StatusCode::OK);
    assert_eq!(challenged_body["mfa"]["method"], "totp");
    let challenge_id = challenged_body["mfa"]["challenge_id"]
        .as_str()
        .expect("challenge_id");
    let code = totp_code(secret, "owner");

    let verify = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/totp/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"challenge_id":"{challenge_id}","code":"{code}"}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(verify.status(), StatusCode::OK);
    assert!(verify.headers().get(header::SET_COOKIE).is_some());
    let _ = verify.into_body().collect().await;
}

/// Policy plus an existing passkey refuses password login with `passkey_required`.
#[tokio::test]
async fn require_second_factor_blocks_password_when_passkeys_exist() {
    let (state, app, library) = phase2_harness("op-token-mfa-policy").await;
    {
        let mut cfg = state.config.write().await;
        cfg.daemon.auth.require_second_factor = true;
    }
    let owner = library
        .get_user_by_login_name("owner")
        .await
        .unwrap()
        .unwrap();
    library
        .insert_webauthn_credential(owner.id, "cred-policy", "{}", Some("Laptop"))
        .await
        .unwrap();
    let password = phase2_owner_password();
    let login = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/password")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"login":"owner","password":"{password}"}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    let (status, body) = json_of(login).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "passkey_required");
}

/// Owners can read `daemon.auth.require_second_factor`; only the operator changes it.
#[tokio::test]
async fn mfa_policy_get_and_put() {
    let (state, app, library) = phase2_harness("op-token-mfa-put").await;
    let dir = tempfile::tempdir().unwrap();
    {
        let mut cfg = state.config.write().await;
        cfg.paths = Some(bookclerk_config::Paths::from_files_dir(
            dir.path().to_path_buf(),
        ));
        cfg.write_toml_file(&cfg.paths().config_file).unwrap();
    }
    let cookie = crate::auth::tests::portal_cookie_for(&library, "test", "admin-ext").await;
    let get = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/mfa-policy")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let (get_status, get_body) = json_of(get).await;
    assert_eq!(get_status, StatusCode::OK);
    assert_eq!(get_body["require_second_factor"], false);

    // An Owner's everyday session, however fresh, cannot change it.
    let owner_put = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/mfa-policy")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(r#"{"require_second_factor":true}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(owner_put.status(), StatusCode::UNAUTHORIZED);
    assert!(!state.config.read().await.daemon.auth.require_second_factor);

    let put = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/mfa-policy")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, "Bearer op-token-mfa-put")
                .body(Body::from(r#"{"require_second_factor":true}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    let (put_status, put_body) = json_of(put).await;
    assert_eq!(put_status, StatusCode::OK);
    assert_eq!(put_body["require_second_factor"], true);
    assert!(state.config.read().await.daemon.auth.require_second_factor);
}

/// The actions that need elevation refuse an Owner's everyday session
/// and still let the Owner read; the operator can change them.
#[tokio::test]
async fn elevation_routes_refuse_owner_sessions() {
    let (_state, app, library) = phase2_harness("op-token-elevation-moves").await;
    let cookie = crate::auth::tests::portal_cookie_for(&library, "test", "admin-ext").await;
    let client =
        r#"{"client_id":"abs","redirect_uris":["https://abs.example/cb"],"confidential":false}"#;
    let refused: [(&str, &str, &str); 7] = [
        ("POST", "/api/auth/oidc/clients", client),
        ("PUT", "/api/auth/oidc/clients/abs", client),
        ("DELETE", "/api/auth/oidc/clients/abs", ""),
        ("POST", "/api/auth/oidc/clients/abs/rotate-secret", "{}"),
        (
            "PUT",
            "/api/auth/mfa-policy",
            r#"{"require_second_factor":true}"#,
        ),
        (
            "PUT",
            "/api/auth/oidc/config",
            r#"{"enabled":true,"providers":[]}"#,
        ),
        ("DELETE", "/api/config/nodes/some-node", ""),
    ];
    for (method, uri, body) in refused {
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{method} {uri}");
    }
    for uri in [
        "/api/auth/oidc/clients",
        "/api/auth/mfa-policy",
        "/api/auth/oidc/config",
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
        assert_eq!(res.status(), StatusCode::OK, "GET {uri}");
    }
    let created = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/oidc/clients")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, "Bearer op-token-elevation-moves")
                .body(Body::from(client))
                .unwrap(),
        )
        .await
        .unwrap();
    let (status, body) = json_of(created).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["client_id"], "abs");
}

/// Wrong password is a JSON 401, not the branded operator-token copy.
#[tokio::test]
async fn password_login_wrong_password_returns_invalid_credentials() {
    let (_state, app, _library) = phase2_harness("op-token-bad-pw").await;
    let login = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/password")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"login":"owner","password":"wrong-password"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let (status, body) = json_of(login).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "invalid_credentials");
    assert_eq!(body["message"], "Invalid login or password.");
    let message = body["message"].as_str().unwrap_or("");
    assert!(!message.to_ascii_lowercase().contains("operator token"));
}

/// MFA-required hosts still issue a session so an unenrolled user can enroll or log out.
#[tokio::test]
async fn require_second_factor_unenrolled_login_allows_enroll_and_logout() {
    let (state, app, library) = phase2_harness("op-token-mfa-enroll").await;
    {
        let mut cfg = state.config.write().await;
        cfg.daemon.auth.require_second_factor = true;
    }
    let owner = library
        .get_user_by_login_name("owner")
        .await
        .unwrap()
        .unwrap();
    assert!(!enrollment_blocks(&state, &library, owner.id, "/api/auth/logout").await);
    assert!(!enrollment_blocks(&state, &library, owner.id, "/api/portal/logout").await);
    assert!(!enrollment_blocks(&state, &library, owner.id, "/api/auth/totp/enroll/begin").await);
    assert!(
        !enrollment_blocks(
            &state,
            &library,
            owner.id,
            "/api/auth/passkeys/register/begin"
        )
        .await
    );
    assert!(enrollment_blocks(&state, &library, owner.id, "/api/wishlist").await);
    assert!(enrollment_blocks(&state, &library, owner.id, "/api/auth/mfa-policy").await);

    let password = phase2_owner_password();
    let login = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/password")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"login":"owner","password":"{password}"}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .expect("session cookie")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let _ = login.into_body().collect().await;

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
    let (me_status, me_body) = json_of(me).await;
    assert_eq!(me_status, StatusCode::OK);
    assert_eq!(me_body["authenticated"], true);
    assert_eq!(me_body["second_factor"]["required"], true);
    assert_eq!(me_body["second_factor"]["enrolled"], false);

    let blocked = app
        .oneshot(
            Request::builder()
                .uri("/api/wishlist")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let (blocked_status, blocked_body) = json_of(blocked).await;
    assert_eq!(blocked_status, StatusCode::FORBIDDEN);
    assert_eq!(blocked_body["error"], "mfa_enrollment_required");
}

/// Unenrolled Owners cannot weaken host MFA policy; operator Bearer still can.
#[tokio::test]
async fn unenrolled_owner_cannot_disable_required_mfa_policy() {
    let (state, app, _library) = phase2_harness("op-token-mfa-policy-gate").await;
    let dir = tempfile::tempdir().unwrap();
    {
        let mut cfg = state.config.write().await;
        cfg.daemon.auth.require_second_factor = true;
        cfg.paths = Some(bookclerk_config::Paths::from_files_dir(
            dir.path().to_path_buf(),
        ));
        cfg.write_toml_file(&cfg.paths().config_file).unwrap();
    }
    let password = phase2_owner_password();
    let login = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/password")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"login":"owner","password":"{password}"}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .expect("session cookie")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let _ = login.into_body().collect().await;

    let get = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/mfa-policy")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let (get_status, get_body) = json_of(get).await;
    assert_eq!(get_status, StatusCode::FORBIDDEN);
    assert_eq!(get_body["error"], "mfa_enrollment_required");

    let put = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/mfa-policy")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from(r#"{"require_second_factor":false}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(put.status(), StatusCode::UNAUTHORIZED);
    assert!(state.config.read().await.daemon.auth.require_second_factor);

    let recovery = app
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/auth/mfa-policy")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, "Bearer op-token-mfa-policy-gate")
                .body(Body::from(r#"{"require_second_factor":false}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    let (recovery_status, recovery_body) = json_of(recovery).await;
    assert_eq!(recovery_status, StatusCode::OK);
    assert_eq!(recovery_body["require_second_factor"], false);
    assert!(!state.config.read().await.daemon.auth.require_second_factor);
}

/// Enrollment-restricted Owners cannot scan, manage OIDC clients, or provision users.
#[tokio::test]
async fn unenrolled_owner_cannot_use_admin_routes() {
    let (state, app, _library) = phase2_harness("op-token-mfa-admin-gate").await;
    {
        let mut cfg = state.config.write().await;
        cfg.daemon.auth.require_second_factor = true;
    }
    let password = phase2_owner_password();
    let login = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/auth/password")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(
                    r#"{{"login":"owner","password":"{password}"}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login.status(), StatusCode::OK);
    let cookie = login
        .headers()
        .get(header::SET_COOKIE)
        .expect("session cookie")
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();
    let _ = login.into_body().collect().await;

    let scan = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/library/scan")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, &cookie)
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    let (scan_status, scan_body) = json_of(scan).await;
    assert_eq!(scan_status, StatusCode::FORBIDDEN);
    assert_eq!(scan_body["error"], "mfa_enrollment_required");

    let oidc = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/auth/oidc/clients")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let (oidc_status, oidc_body) = json_of(oidc).await;
    assert_eq!(oidc_status, StatusCode::FORBIDDEN);
    assert_eq!(oidc_body["error"], "mfa_enrollment_required");

    let users = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/users")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(users.status(), StatusCode::FORBIDDEN);
    let _ = users.into_body().collect().await;

    let recovery = app
        .oneshot(
            Request::builder()
                .uri("/api/users")
                .header(header::AUTHORIZATION, "Bearer op-token-mfa-admin-gate")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(recovery.status(), StatusCode::OK);
    let _ = recovery.into_body().collect().await;
}
