use super::*;
use bookclerk_library::{UserRole, UserStatus};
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

/// The library's relying party as the tests reach it.
const ORIGIN: &str = "http://localhost:8787";

/// The lockout's key for requests with no peer address, as the tests send.
const THROTTLE_KEY: &str = "unknown";

/// Failures that lock a client out by default (`login_max_failures`).
const MAX_FAILURES: u32 = 5;

/// A library with an Owner whose passkey, made through the routes, sits on
/// `authenticator`.
struct PasskeyHarness {
    /// The daemon's state.
    state: std::sync::Arc<crate::api::AppState>,
    /// The daemon's router.
    app: axum::Router,
    /// The library behind both.
    library: bookclerk_library::LibraryStore,
    /// The Owner's `users.id`.
    owner: i64,
    /// The device holding the Owner's passkey.
    authenticator: SoftPasskey,
    /// The passkey's base64url credential id.
    credential_id: String,
}

/// Builds a [`PasskeyHarness`], checking the registration options on the way.
async fn passkey_harness(token: &str) -> PasskeyHarness {
    use crate::auth::tests::{phase2_harness, phase2_owner_password, portal_cookie_for};

    let (state, app, library) = phase2_harness(token).await;
    state.config.write().await.integrations.public_origin = Some(ORIGIN.into());
    let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
    let owner = library
        .get_portal_identity("test", "admin-ext")
        .await
        .unwrap()
        .and_then(|identity| identity.user_id)
        .expect("bridged owner");
    library
        .set_user_login_name(owner, Some("passkey-owner"))
        .await
        .unwrap();
    let mut authenticator = SoftPasskey::new(true);
    let (status, begun) = post_json(
        &app,
        "/api/auth/passkeys/register/begin",
        Some(&cookie),
        Some(serde_json::json!({ "current_password": phase2_owner_password() })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{begun}");
    // Asked for, not demanded: a key with no room for one still registers.
    let selection = &begun["publicKey"]["authenticatorSelection"];
    assert_eq!(selection["residentKey"], "preferred", "{selection}");
    assert_eq!(selection["requireResidentKey"], false, "{selection}");
    assert_eq!(selection["userVerification"], "required", "{selection}");
    let creation: CreationChallengeResponse =
        serde_json::from_value(serde_json::json!({ "publicKey": begun["publicKey"] })).unwrap();
    let attestation = authenticator
        .do_registration(Url::parse(ORIGIN).unwrap(), creation)
        .expect("authenticator registers");
    let credential_id = attestation.id.clone();
    let (status, stored) = post_json(
        &app,
        "/api/auth/passkeys/register/finish",
        Some(&cookie),
        Some(serde_json::json!({
            "challenge_id": begun["challenge_id"],
            "credential": attestation,
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stored}");
    PasskeyHarness {
        state,
        app,
        library,
        owner,
        authenticator,
        credential_id,
    }
}

impl PasskeyHarness {
    /// Begins a sign-in that names no account.
    async fn begin(&self) -> (StatusCode, Value) {
        let body = Some(serde_json::json!({}));
        post_json(&self.app, "/api/auth/passkeys/login/begin", None, body).await
    }

    /// Finishes a sign-in with `answer`.
    async fn finish(&self, answer: &Value) -> StatusCode {
        let uri = "/api/auth/passkeys/login/finish";
        post_json(&self.app, uri, None, Some(answer.clone()))
            .await
            .0
    }

    /// Begins a sign-in that names no account and answers it as a browser
    /// does with the Owner's discoverable passkey, saying it is `handle`'s.
    ///
    /// The software authenticator keeps no list of its passkeys and sends no
    /// user handle, so the test picks the passkey and adds the handle.
    async fn answer(&mut self, handle: Option<&[u8]>) -> Value {
        let (status, begun) = self.begin().await;
        assert_eq!(status, StatusCode::OK, "{begun}");
        let mut public_key = begun["publicKey"].clone();
        public_key["allowCredentials"] =
            serde_json::json!([{ "type": "public-key", "id": self.credential_id }]);
        let request: RequestChallengeResponse =
            serde_json::from_value(serde_json::json!({ "publicKey": public_key })).unwrap();
        let assertion = self
            .authenticator
            .do_authentication(Url::parse(ORIGIN).unwrap(), request)
            .expect("authenticator signs");
        let mut credential = serde_json::to_value(assertion).unwrap();
        credential["response"]["userHandle"] = handle.map(cred_id_b64).into();
        serde_json::json!({ "challenge_id": begun["challenge_id"], "credential": credential })
    }
}

/// The user handle the library gives `user`.
fn handle(user: i64) -> Vec<u8> {
    bookclerk_library::passkey_user_handle(user)
        .as_bytes()
        .to_vec()
}

/// A sign-in that names no account is asked for the same way whoever asks,
/// and the passkey that answers names the account. A challenge works once,
/// and a disabled user's passkey still says so only after it verified.
#[tokio::test]
async fn a_passkey_signs_in_without_a_username() {
    let mut kit = passkey_harness("op-token-passkey-unnamed").await;
    let (status, begun) = kit.begin().await;
    assert_eq!(status, StatusCode::OK, "{begun}");
    assert_eq!(
        begun["publicKey"]["allowCredentials"],
        serde_json::json!([]),
        "no passkey is named"
    );
    assert_eq!(begun["publicKey"]["userVerification"], "required");
    assert_eq!(begun.get("mediation"), None, "a prompt, not autofill");

    let owner = handle(kit.owner);
    let answer = kit.answer(Some(&owner)).await;
    assert_eq!(kit.finish(&answer).await, StatusCode::OK);
    assert_eq!(
        kit.finish(&answer).await,
        StatusCode::BAD_REQUEST,
        "a challenge is used once"
    );

    // A second Owner, so that the first may be disabled.
    kit.library
        .create_user(UserRole::Owner, Some("Second"), None)
        .await
        .unwrap();
    kit.library
        .set_user_status(kit.owner, UserStatus::Disabled)
        .await
        .unwrap();
    let answer = kit.answer(Some(&owner)).await;
    assert_eq!(kit.finish(&answer).await, StatusCode::FORBIDDEN);
}

/// An assertion signs in only the account its passkey is stored for: every
/// other claim, and a signature that does not verify, answers one 401.
#[tokio::test]
async fn an_unnamed_sign_in_trusts_no_claim() {
    let mut kit = passkey_harness("op-token-passkey-claims").await;
    let other = kit
        .library
        .create_user(UserRole::Administrator, Some("Other"), None)
        .await
        .unwrap()
        .id;
    let owner = handle(kit.owner);
    let mut refused = Vec::new();
    refused.push(("no user handle", kit.answer(None).await));
    refused.push(("another user's", kit.answer(Some(&handle(other))).await));
    refused.push(("nobody's", kit.answer(Some(&handle(9_999))).await));
    refused.push(("a foreign handle", kit.answer(Some(&[7; 16])).await));
    let mut unknown = kit.answer(Some(&owner)).await;
    let id = cred_id_b64([9_u8; 32]);
    unknown["credential"]["id"] = id.clone().into();
    unknown["credential"]["rawId"] = id.into();
    refused.push(("an unknown passkey", unknown));
    let mut forged = kit.answer(Some(&owner)).await;
    let earlier = kit.answer(Some(&owner)).await;
    forged["credential"]["response"]["signature"] =
        earlier["credential"]["response"]["signature"].clone();
    refused.push(("another challenge's signature", forged));
    for (what, answer) in refused {
        assert_eq!(
            kit.finish(&answer).await,
            StatusCode::UNAUTHORIZED,
            "{what}"
        );
        // Apart from the lockout, which has its own test.
        let auth = kit.state.auth_snapshot().await;
        auth.clear_login_failures(THROTTLE_KEY).await;
    }

    // A challenge for a named account is not answered by claiming one.
    let (_, named) = post_json(
        &kit.app,
        "/api/auth/passkeys/login/begin",
        None,
        Some(serde_json::json!({ "login": "passkey-owner" })),
    )
    .await;
    let mut crossed = kit.answer(Some(&owner)).await;
    crossed["challenge_id"] = named["challenge_id"].clone();
    assert_eq!(kit.finish(&crossed).await, StatusCode::UNAUTHORIZED);
}

/// Refused passkeys count toward the client's lockout, which then holds
/// both steps; beginning a sign-in clears nothing, and finishing one does.
#[tokio::test]
async fn passkey_sign_in_shares_the_lockout() {
    let mut kit = passkey_harness("op-token-passkey-lockout").await;
    let auth = kit.state.auth_snapshot().await;
    let owner = handle(kit.owner);

    // One short of the lockout, then a real sign-in: the count starts over.
    for _ in 1..MAX_FAILURES {
        let answer = kit.answer(None).await;
        assert_eq!(kit.finish(&answer).await, StatusCode::UNAUTHORIZED);
    }
    let answer = kit.answer(Some(&owner)).await;
    assert_eq!(kit.finish(&answer).await, StatusCode::OK);

    let good = kit.answer(Some(&owner)).await;
    for _ in 0..MAX_FAILURES {
        // Each begins a sign-in first, which must not clear the count.
        let answer = kit.answer(None).await;
        assert_eq!(kit.finish(&answer).await, StatusCode::UNAUTHORIZED);
    }
    assert!(auth.login_throttle_check(THROTTLE_KEY).await.is_some());
    assert_eq!(kit.begin().await.0, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(kit.finish(&good).await, StatusCode::TOO_MANY_REQUESTS);
    // The lockout spent no challenge.
    auth.clear_login_failures(THROTTLE_KEY).await;
    assert_eq!(kit.finish(&good).await, StatusCode::OK);
}
