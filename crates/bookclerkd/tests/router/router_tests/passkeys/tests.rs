use super::*;
use webauthn_authenticator_rs::softpasskey::SoftPasskey;
use webauthn_authenticator_rs::WebauthnAuthenticator;

/// Posts `body` (or nothing, without the JSON content type, when
/// `body` is `None`) to `uri` as the signed-in browser, and returns the
/// status and the JSON answer (`Null` for an empty or non-JSON body).
async fn post_json(
    app: &axum::Router,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    use axum::body::Body;
    use axum::http::{header, Request};
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    let mut request = Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::ORIGIN, "http://localhost:8787");
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    let request = match body {
        Some(body) => request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::from("{}")),
    }
    .unwrap();
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// The three `finish` routes read the browser's credential straight into
/// WebAuthn's typed structs: a software authenticator registers, signs in
/// and elevates through the HTTP routes, while a credential of the wrong
/// shape is refused `422` and a body without the JSON content type `415`,
/// the JSON extractor's documented answers.
#[tokio::test]
async fn finish_routes_take_typed_credentials() {
    use crate::auth::tests::{phase2_harness, phase2_owner_password, portal_cookie_for};

    let (state, app, library) = phase2_harness("op-token-passkey-finish").await;
    {
        let mut cfg = state.config.write().await;
        cfg.integrations.public_origin = Some("http://localhost:8787".into());
    }
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    // The bridged Owner signs in by this login name below.
    let owner_id = library
        .get_portal_identity("test", "admin-ext")
        .await
        .unwrap()
        .and_then(|identity| identity.user_id)
        .expect("bridged owner");
    library
        .set_user_login_name(owner_id, Some("passkey-owner"))
        .await
        .unwrap();
    let origin = Url::parse("http://localhost:8787").unwrap();
    let mut authenticator = SoftPasskey::new(true);

    let (status, begun) = post_json(
        &app,
        "/api/auth/passkeys/register/begin",
        Some(&cookie),
        Some(serde_json::json!({ "current_password": phase2_owner_password() })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{begun}");
    let creation: CreationChallengeResponse =
        serde_json::from_value(serde_json::json!({ "publicKey": begun["publicKey"] })).unwrap();
    let attestation = authenticator
        .do_registration(origin.clone(), creation)
        .expect("authenticator registers");

    let (status, _) = post_json(
        &app,
        "/api/auth/passkeys/register/finish",
        Some(&cookie),
        Some(serde_json::json!({
            "challenge_id": begun["challenge_id"],
            "credential": { "id": "not-a-credential" },
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "a malformed attestation"
    );
    let (status, _) = post_json(
        &app,
        "/api/auth/passkeys/register/finish",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let (status, stored) = post_json(
        &app,
        "/api/auth/passkeys/register/finish",
        Some(&cookie),
        Some(serde_json::json!({
            "challenge_id": begun["challenge_id"],
            "credential": attestation,
            "name": "Test key",
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stored}");

    let (status, begun) = post_json(
        &app,
        "/api/auth/passkeys/login/begin",
        None,
        Some(serde_json::json!({ "login": "passkey-owner" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{begun}");
    let request: RequestChallengeResponse =
        serde_json::from_value(serde_json::json!({ "publicKey": begun["publicKey"] })).unwrap();
    let assertion = authenticator
        .do_authentication(origin.clone(), request)
        .expect("authenticator signs in");
    let (status, _) = post_json(
        &app,
        "/api/auth/passkeys/login/finish",
        None,
        Some(serde_json::json!({
            "challenge_id": begun["challenge_id"],
            "credential": { "type": "public-key" },
        })),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "a malformed assertion"
    );
    let (status, signed_in) = post_json(
        &app,
        "/api/auth/passkeys/login/finish",
        None,
        Some(serde_json::json!({
            "challenge_id": begun["challenge_id"],
            "credential": assertion,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{signed_in}");

    let (status, begun) = post_json(
        &app,
        "/api/auth/passkeys/elevate/begin",
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{begun}");
    let request: RequestChallengeResponse =
        serde_json::from_value(serde_json::json!({ "publicKey": begun["publicKey"] })).unwrap();
    let assertion = authenticator
        .do_authentication(origin, request)
        .expect("authenticator elevates");
    let (status, elevated) = post_json(
        &app,
        "/api/auth/passkeys/elevate/finish",
        Some(&cookie),
        Some(serde_json::json!({
            "challenge_id": begun["challenge_id"],
            "credential": assertion,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{elevated}");
}
