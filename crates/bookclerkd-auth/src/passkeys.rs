//! WebAuthn passkeys for User login and Owner elevation.
//!
//! Passkeys are the User-plane hatch when an upstream IdP is down. The Operator
//! token remains host break-glass and is never a passkey subject.

use crate::openapi::{Access, RouteGroup};
use std::sync::Arc;
use utoipa_axum::{router::OpenApiRouter, routes};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use bookclerk_library::{claimed_passkey, passkey_user_handle, LibraryStore, UserRole, UserStatus};
use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;
use uuid::Uuid;
use webauthn_rs::prelude::{
    AuthenticationResult, CreationChallengeResponse, DiscoverableAuthentication, Passkey,
    PasskeyAuthentication, PasskeyRegistration, PublicKeyCredential, RegisterPublicKeyCredential,
    RequestChallengeResponse, Webauthn, WebauthnBuilder,
};

use crate::api::AppState;
use crate::auth::{
    issue_elevation, issue_portal_session, require_portal_identity, require_recent_portal_reauth,
    resolve_portal_caller_identity, CallerRefusal, ClientIp, Elevated, OkResponse,
    PortalSessionIssued,
};
use bookclerkd_core::account_throttle::SignInAccount;

/// Passkey HTTP routes. They carry no auth layer: each handler resolves the
/// session it needs.
///
/// # Returns
///
/// One public group.
// Out of line so it is optimized apart from `api::route_groups`.
#[inline(never)]
#[doc(hidden)]
pub fn route_groups() -> Vec<RouteGroup> {
    let routes = OpenApiRouter::new()
        .routes(routes!(list_passkeys))
        .routes(routes!(register_begin))
        .routes(routes!(register_finish))
        .routes(routes!(delete_passkey))
        .routes(routes!(login_begin))
        .routes(routes!(login_finish))
        .routes(routes!(elevate_begin))
        .routes(routes!(elevate_finish));
    vec![RouteGroup::new(routes, Access::Public)]
}

/// Builds a WebAuthn relying party from `origin` (`rp_id` = host).
///
/// # Arguments
///
/// * `origin` - Absolute origin (`scheme://host[:port]`). Loopback IPs should
///   already have been rewritten to `localhost` by [`crate::origin::rewrite_loopback_host`].
///
/// # Errors
///
/// Returns 400 when the URL has no registrable domain (raw IPs are not valid
/// WebAuthn RP IDs). Returns 500 when the builder otherwise fails.
#[doc(hidden)]
pub fn build_webauthn(origin: &str) -> Result<Webauthn, StatusCode> {
    let origin = origin.trim().trim_end_matches('/');
    let url = Url::parse(origin).map_err(|_| StatusCode::BAD_REQUEST)?;
    let rp_id = url.host_str().ok_or(StatusCode::BAD_REQUEST)?;
    if url.domain().is_none() {
        tracing::warn!(
            origin,
            rp_id,
            "webauthn RP origin has no domain (use localhost or integrations.public_origin)"
        );
        return Err(StatusCode::BAD_REQUEST);
    }
    WebauthnBuilder::new(rp_id, &url)
        .map_err(|err| {
            tracing::error!(origin, rp_id, %err, "webauthn relying party rejected origin");
            StatusCode::BAD_REQUEST
        })?
        .rp_name("Bookclerk")
        .build()
        .map_err(|err| {
            tracing::error!(origin, %err, "webauthn builder failed");
            StatusCode::INTERNAL_SERVER_ERROR
        })
}

/// Rewrites loopback IP origins to `localhost` so webauthn-rs can treat them as
/// an effective domain (`Url::domain()` is `None` for `127.0.0.1` / `::1`).
///
/// Uses `integrations.public_origin`, else the request `Origin`, else localhost.
///
/// Loopback IPs are rewritten to `localhost`. The tray and `cargo dev` open
/// `http://localhost:8787`; `http://127.0.0.1` is not a valid WebAuthn RP ID.
///
/// # Arguments
///
/// * `state` - Daemon state (reads `integrations.public_origin`).
/// * `headers` - Used for `Origin` when `public_origin` is unset.
///
/// # Errors
///
/// Returns 400 when the resolved origin is not a valid WebAuthn RP.
#[doc(hidden)]
pub async fn origin_webauthn(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Webauthn, StatusCode> {
    let cfg = state.config.read().await;
    let origin = crate::origin::effective_origin_from_config(&cfg, Some(headers));
    drop(cfg);
    build_webauthn(&origin)
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// WebAuthn creation options for `navigator.credentials.create()`, plus the challenge id for the finish step.
pub struct PasskeyCreationOptions {
    /// Server-issued challenge id to send back with the attestation; consumed once, five-minute lifetime.
    #[schema(example = "6d2f0c1e-8a4b-4f3d-9e7c-5b1a2c3d4e5f")]
    pub challenge_id: String,
    /// The W3C `PublicKeyCredentialCreationOptions`, with binary fields base64url-encoded.
    #[serde(rename = "publicKey")]
    #[schema(schema_with = public_key_creation_schema)]
    pub public_key: Value,
}

/// Schema for the `publicKey` member of [`PasskeyCreationOptions`].
fn public_key_creation_schema() -> utoipa::openapi::schema::Schema {
    utoipa::openapi::ObjectBuilder::new()
        .schema_type(utoipa::openapi::schema::SchemaType::AnyValue)
        .description(Some(
            "W3C PublicKeyCredentialCreationOptions (relying party, user, challenge, algorithms, excluded credentials), binary fields base64url-encoded.",
        ))
        .examples([serde_json::json!({
            "rp": { "name": "Bookclerk", "id": "books.example.com" },
            "user": { "id": "AAAAAAAAAAAAAAAAAAAABw", "name": "sam", "displayName": "Sam" },
            "challenge": "k9u2Xo3cZ1Qp7mT4vW8yA2bC5dE6fG7hI8jK9lM0nO1",
            "pubKeyCredParams": [{ "type": "public-key", "alg": -7 }, { "type": "public-key", "alg": -257 }],
            "timeout": 60000,
            "attestation": "none",
            "excludeCredentials": [],
            "authenticatorSelection": { "residentKey": "preferred", "requireResidentKey": false, "userVerification": "required" }
        })])
        .build()
        .into()
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// WebAuthn request options for `navigator.credentials.get()`, plus the challenge id for the finish step.
pub struct PasskeyRequestOptions {
    /// Server-issued challenge id to send back with the assertion; consumed once, five-minute lifetime.
    #[schema(example = "6d2f0c1e-8a4b-4f3d-9e7c-5b1a2c3d4e5f")]
    pub challenge_id: String,
    /// The W3C `PublicKeyCredentialRequestOptions`, with binary fields base64url-encoded.
    #[serde(rename = "publicKey")]
    #[schema(schema_with = public_key_request_schema)]
    pub public_key: Value,
    /// Credential mediation the daemon asks the browser for; absent unless
    /// conditional mediation was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "conditional")]
    pub mediation: Option<String>,
}

/// Schema for the `publicKey` member of [`PasskeyRequestOptions`].
fn public_key_request_schema() -> utoipa::openapi::schema::Schema {
    utoipa::openapi::ObjectBuilder::new()
        .schema_type(utoipa::openapi::schema::SchemaType::AnyValue)
        .description(Some(
            "W3C PublicKeyCredentialRequestOptions (challenge, relying party id, allowed credentials), binary fields base64url-encoded.",
        ))
        .examples([serde_json::json!({
            "challenge": "k9u2Xo3cZ1Qp7mT4vW8yA2bC5dE6fG7hI8jK9lM0nO1",
            "rpId": "books.example.com",
            "timeout": 60000,
            "userVerification": "preferred",
            "allowCredentials": [{ "type": "public-key", "id": "pQECAyYgASFYIE" }]
        })])
        .build()
        .into()
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body for `GET /api/auth/passkeys`.
pub struct PasskeysResponse {
    /// The caller's passkeys, oldest first.
    pub passkeys: Vec<PasskeySummary>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// One stored passkey.
pub struct PasskeySummary {
    /// Row id, for `DELETE /api/auth/passkeys/{id}`.
    #[schema(example = 4)]
    pub id: i64,
    /// Base64url credential id the authenticator reports.
    #[schema(example = "pQECAyYgASFYIE9ZJ2kLm3nO4pQ5rS6tU7vW8xY9zA0")]
    pub credential_id: String,
    /// Label chosen at registration (`Passkey` when none was given).
    #[schema(example = "YubiKey 5C")]
    pub name: String,
}

/// Splits a webauthn-rs challenge response into its `publicKey` member and
/// the optional `mediation` it carries, so the typed ceremony bodies serialize
/// exactly what the library produced.
///
/// # Errors
///
/// Returns 500 when the options do not serialize to an object with a `publicKey` member.
#[doc(hidden)]
pub fn split_ceremony<T: serde::Serialize>(
    inner: &T,
) -> Result<(Value, Option<String>), StatusCode> {
    let Value::Object(mut obj) =
        serde_json::to_value(inner).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    else {
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    };
    let public_key = obj
        .remove("publicKey")
        .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    let mediation = obj
        .remove("mediation")
        .and_then(|value| value.as_str().map(str::to_owned));
    Ok((public_key, mediation))
}

/// Builds the creation-ceremony body with the challenge id for the finish step.
///
/// # Errors
///
/// Returns 500 when the options do not serialize (see [`split_ceremony`]).
#[doc(hidden)]
pub fn creation_options(
    challenge_id: &str,
    ccr: &CreationChallengeResponse,
) -> Result<Json<PasskeyCreationOptions>, StatusCode> {
    let (mut public_key, _) = split_ceremony(ccr)?;
    // Ask for a passkey the browser can list, so its owner signs in without
    // a username. Only preferred: a security key with no room for one still
    // registers, and signs in with a username.
    if let Some(Value::Object(selection)) = public_key.get_mut("authenticatorSelection") {
        selection.insert(String::from("residentKey"), Value::from("preferred"));
    }
    Ok(Json(PasskeyCreationOptions {
        challenge_id: challenge_id.to_owned(),
        public_key,
    }))
}

/// Builds the request-ceremony body with the challenge id for the finish step.
///
/// # Errors
///
/// Returns 500 when the options do not serialize (see [`split_ceremony`]).
#[doc(hidden)]
pub fn request_options(
    challenge_id: &str,
    rcr: &RequestChallengeResponse,
) -> Result<Json<PasskeyRequestOptions>, StatusCode> {
    let (public_key, mediation) = split_ceremony(rcr)?;
    Ok(Json(PasskeyRequestOptions {
        challenge_id: challenge_id.to_owned(),
        public_key,
        mediation,
    }))
}

/// Encodes a credential id as URL-safe base64 without padding.
#[doc(hidden)]
pub fn cred_id_b64(id: impl AsRef<[u8]>) -> String {
    URL_SAFE_NO_PAD.encode(id.as_ref())
}

/// Trims a passkey label and falls back to `Passkey` when empty (max 80 chars).
///
/// # Arguments
///
/// * `name` - Optional label from the register-finish body.
///
/// # Returns
///
/// A non-empty display name of at most 80 characters.
#[doc(hidden)]
pub fn normalize_passkey_name(name: Option<&str>) -> String {
    let trimmed: String = name.unwrap_or("").trim().chars().take(80).collect();
    if trimmed.is_empty() {
        String::from("Passkey")
    } else {
        trimmed
    }
}

/// Resolves the signed-in local user from the portal session.
///
/// # Errors
///
/// 401 when nobody is signed in or the user is gone, and the session-check
/// 503 when the session or its user could not be read.
#[doc(hidden)]
pub async fn require_user(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<bookclerk_library::UserRecord, CallerRefusal> {
    let library = state.library_snapshot().await;
    let identity = require_portal_identity(&library, headers).await?;
    let (_, _, user, _) = resolve_portal_caller_identity(&library, &identity).await?;
    let Some(me) = user else {
        return Err(StatusCode::UNAUTHORIZED.into());
    };
    Ok(library
        .get_user(me.id)
        .await
        .map_err(|_| CallerRefusal::SessionCheckUnavailable)?
        .ok_or(StatusCode::UNAUTHORIZED)?)
}

/// Lists this user's stored passkeys as `{ id, credential_id }` rows.
#[utoipa::path(
    get,
    path = "/api/auth/passkeys",
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "The caller's passkeys.", body = PasskeysResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 500, description = "The passkeys could not be read."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn list_passkeys(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<PasskeysResponse>, CallerRefusal> {
    let user = require_user(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let rows = library
        .list_webauthn_credentials(user.id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let passkeys = rows
        .into_iter()
        .map(|row| PasskeySummary {
            id: row.id,
            credential_id: row.credential_id,
            name: row.name.unwrap_or_else(|| String::from("Passkey")),
        })
        .collect();
    Ok(Json(PasskeysResponse { passkeys }))
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// Optional current password for step-up before register or delete.
#[schema(as = PasskeyReauthBody)]
#[doc(hidden)]
pub struct ReauthBody {
    #[serde(default)]
    /// Password used for recent-reauth when the user already has a credential.
    #[schema(example = "correct horse battery staple")]
    pub current_password: Option<String>,
}

/// Starts passkey registration (skips reauth only for first local-only setup).
#[utoipa::path(
    post,
    path = "/api/auth/passkeys/register/begin",
    request_body = ReauthBody,
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "WebAuthn creation options.", body = PasskeyCreationOptions),
        (status = 400, description = "The daemon's origin is not a valid WebAuthn relying party (set `integrations.public_origin`)."),
        (status = 401, description = "The caller is not signed in, or the session is older than fifteen minutes and `current_password` is missing or wrong."),
        (status = 429, description = "Too many wrong `current_password` attempts for this account; try again after the lockout."),
        (status = 500, description = "The library could not be read, or the challenge could not be stored."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn register_begin(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<ReauthBody>,
) -> Result<Json<PasskeyCreationOptions>, CallerRefusal> {
    let user = require_user(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let existing_count = library
        .count_webauthn_credentials(user.id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let initial_setup = existing_count == 0
        && library
            .get_user_password_hash(user.id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .is_none()
        && library
            .list_portal_identities_for_user(user.id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .iter()
            .all(|p| p.provider == "local");
    if !initial_setup {
        require_recent_portal_reauth(&state, &headers, user.id, body.current_password.as_deref())
            .await?;
    }
    let webauthn = origin_webauthn(&state, &headers).await?;
    let existing = library
        .list_webauthn_credentials(user.id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let exclude: Vec<Passkey> = existing
        .iter()
        .filter_map(|row| serde_json::from_str(&row.passkey_json).ok())
        .collect();
    let exclude_ids = exclude.iter().map(|pk| pk.cred_id().clone()).collect();
    let user_uuid = passkey_user_handle(user.id);
    let name = user
        .login_name
        .as_deref()
        .or(user.email.as_deref())
        .unwrap_or("bookclerk-user");
    let display = user.display_name.as_deref().unwrap_or(name);
    let (ccr, reg_state) = webauthn
        .start_passkey_registration(user_uuid, name, display, Some(exclude_ids))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let challenge_id = Uuid::new_v4().to_string();
    let state_json =
        serde_json::to_string(&reg_state).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    library
        .insert_webauthn_challenge(
            &challenge_id,
            Some(user.id),
            "register",
            &state_json,
            Utc::now() + ChronoDuration::minutes(5),
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(creation_options(&challenge_id, &ccr)?)
}

/// Schema for a passkey authentication assertion, the only credential a
/// step-up (such as a password reset's passkey check) accepts.
pub(crate) fn assertion_schema() -> utoipa::openapi::schema::Schema {
    utoipa::openapi::ObjectBuilder::new()
        .schema_type(utoipa::openapi::schema::SchemaType::AnyValue)
        .description(Some(
            "W3C PublicKeyCredential from `navigator.credentials.get()`, as the browser serializes it: an authentication assertion (`response.authenticatorData`, `clientDataJSON`, `signature`, `userHandle`), binary fields base64url-encoded.",
        ))
        .examples([serde_json::json!({
            "id": "pQECAyYgASFYIE",
            "rawId": "pQECAyYgASFYIE",
            "type": "public-key",
            "response": {
                "authenticatorData": "SZYN5YgOjGh0NBcPZHZgW4_krrmihjLHmVzzuoMdl2MFAAAAAQ",
                "clientDataJSON": "eyJ0eXBlIjoid2ViYXV0aG4uZ2V0IiwiY2hhbGxlbmdlIjoiazl1MlhvM2NaMVFwN21UNHZXOHlBMmJDNWRFNmZHN2hJOGpLOWxNMG5PMSIsIm9yaWdpbiI6Imh0dHBzOi8vYm9va3MuZXhhbXBsZS5jb20ifQ",
                "signature": "MEUCIQDx8n2Y3kP1qT7vW9zA4bC6dE8fG0hJ2kL4mN6oP8qR0wIgS2tU4vW6xY8zA0bC2dE4fG6hJ8kL0mN2oP4qR6sT8uY",
                "userHandle": "AAAAAAAAAAAAAAAAAAAABw"
            },
            "extensions": {}
        })])
        .build()
        .into()
}

/// Schema for the `credential` member of [`RegistrationFinish`] and
/// [`AssertionFinish`]: the browser's
/// `PublicKeyCredential` serialized to JSON, an attestation after
/// `navigator.credentials.create()` or an assertion after
/// `navigator.credentials.get()`, binary fields base64url-encoded.
#[doc(hidden)]
pub fn credential_schema() -> utoipa::openapi::schema::Schema {
    utoipa::openapi::ObjectBuilder::new()
        .schema_type(utoipa::openapi::schema::SchemaType::AnyValue)
        .description(Some(
            "W3C PublicKeyCredential as the browser serializes it: a registration attestation (`response.attestationObject`) or an authentication assertion (`response.authenticatorData`, `signature`, `userHandle`), binary fields base64url-encoded.",
        ))
        .examples([
            serde_json::json!({
                "id": "pQECAyYgASFYIE",
                "rawId": "pQECAyYgASFYIE",
                "type": "public-key",
                "response": {
                    "attestationObject": "o2NmbXRkbm9uZWdhdHRTdG10oGhhdXRoRGF0YViU",
                    "clientDataJSON": "eyJ0eXBlIjoid2ViYXV0aG4uY3JlYXRlIiwiY2hhbGxlbmdlIjoiazl1MlhvM2NaMVFwN21UNHZXOHlBMmJDNWRFNmZHN2hJOGpLOWxNMG5PMSIsIm9yaWdpbiI6Imh0dHBzOi8vYm9va3MuZXhhbXBsZS5jb20ifQ"
                },
                "extensions": {}
            }),
            serde_json::json!({
                "id": "pQECAyYgASFYIE",
                "rawId": "pQECAyYgASFYIE",
                "type": "public-key",
                "response": {
                    "authenticatorData": "SZYN5YgOjGh0NBcPZHZgW4_krrmihjLHmVzzuoMdl2MFAAAAAQ",
                    "clientDataJSON": "eyJ0eXBlIjoid2ViYXV0aG4uZ2V0IiwiY2hhbGxlbmdlIjoiazl1MlhvM2NaMVFwN21UNHZXOHlBMmJDNWRFNmZHN2hJOGpLOWxNMG5PMSIsIm9yaWdpbiI6Imh0dHBzOi8vYm9va3MuZXhhbXBsZS5jb20ifQ",
                    "signature": "MEUCIQDx8n2Y3kP1qT7vW9zA4bC6dE8fG0hJ2kL4mN6oP8qR0wIgS2tU4vW6xY8zA0bC2dE4fG6hJ8kL0mN2oP4qR6sT8uY",
                    "userHandle": "AAAAAAAAAAAAAAAAAAAABw"
                },
                "extensions": {}
            }),
        ])
        .build()
        .into()
}

/// `POST /api/auth/passkeys/register/finish` body: the browser's attestation
/// plus the challenge id from `register/begin`.
///
/// The credential is read straight into WebAuthn's typed attestation, so the
/// handler never decodes caller JSON itself.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct RegistrationFinish {
    /// Server-issued challenge id (consumed once; 5-minute TTL).
    #[schema(example = "6d2f0c1e-8a4b-4f3d-9e7c-5b1a2c3d4e5f")]
    pub challenge_id: String,
    /// Browser `PublicKeyCredential` JSON from `navigator.credentials.create()`.
    #[schema(schema_with = credential_schema)]
    pub credential: Box<RegisterPublicKeyCredential>,
    /// Label stored with the credential (`Passkey` when empty).
    #[serde(default)]
    #[schema(example = "YubiKey 5C")]
    pub name: Option<String>,
}

/// `POST /api/auth/passkeys/login/finish` and `elevate/finish` body: the
/// browser's assertion plus the challenge id from the matching `begin`.
///
/// The credential is read straight into WebAuthn's typed assertion, so the
/// handler never decodes caller JSON itself.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct AssertionFinish {
    /// Server-issued challenge id (consumed once; 5-minute TTL).
    #[schema(example = "6d2f0c1e-8a4b-4f3d-9e7c-5b1a2c3d4e5f")]
    pub challenge_id: String,
    /// Browser `PublicKeyCredential` JSON from `navigator.credentials.get()`.
    #[schema(schema_with = credential_schema)]
    pub credential: Box<PublicKeyCredential>,
}

/// The answer to a stored passkey.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct PasskeyRegistered {
    /// Always `true`.
    #[schema(example = true)]
    ok: bool,
    /// Ten single-use recovery codes, when this is the caller's first
    /// second factor; shown this once. Absent when the caller already had
    /// codes.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = json!(["7K3M-Q9TB-2XWD-HF6P", "M4RE-8N2V-TQ7K-ZC3J"]))]
    recovery_codes: Option<Vec<String>>,
}

/// Completes registration, stores the passkey, and revokes elevated operator sessions.
#[utoipa::path(
    post,
    path = "/api/auth/passkeys/register/finish",
    request_body = RegistrationFinish,
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "The passkey was stored; the first second factor also brings recovery codes.", body = PasskeyRegistered),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The challenge was issued to another user."),
        (status = 400, description = "The challenge is unknown or expired, the attestation is invalid, or the daemon's origin is not a valid WebAuthn relying party."),
        (status = 409, description = "The passkey is already registered."),
        (status = 500, description = "The library could not be read or written."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn register_finish(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<RegistrationFinish>,
) -> Result<Json<PasskeyRegistered>, CallerRefusal> {
    let user = require_user(&state, &headers).await?;
    let webauthn = origin_webauthn(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let Some((Some(uid), state_json)) = library
        .take_webauthn_challenge(
            &body.challenge_id,
            "register",
            &bookclerk_library::ConsumeCallId::new(),
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    else {
        return Err(StatusCode::BAD_REQUEST.into());
    };
    if uid != user.id {
        return Err(StatusCode::FORBIDDEN.into());
    }
    let reg_state: PasskeyRegistration =
        serde_json::from_str(&state_json).map_err(|_| StatusCode::BAD_REQUEST)?;
    let cred = body.credential;
    let passkey = webauthn
        .finish_passkey_registration(&cred, &reg_state)
        .map_err(|_| StatusCode::BAD_REQUEST)?;
    let cred_id = cred_id_b64(passkey.cred_id());
    let passkey_json =
        serde_json::to_string(&passkey).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let name = normalize_passkey_name(body.name.as_deref());
    library
        .insert_webauthn_credential(user.id, &cred_id, &passkey_json, Some(&name))
        .await
        .map_err(|err| {
            if crate::profile::is_unique_violation(&err) {
                StatusCode::CONFLICT
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            }
        })?;
    let _ = library
        .delete_elevated_operator_sessions_for_user(user.id)
        .await;
    let _ = library
        .insert_security_audit_event(&format!("user:{}", user.id), "passkey_register", None)
        .await;
    let recovery_codes = crate::recovery_codes::issue_first_set(&library, user.id).await;
    Ok(Json(PasskeyRegistered {
        ok: true,
        recovery_codes,
    }))
}

/// Deletes one passkey after recent reauth; 404 when the id is not this
/// user's. The recovery codes go too when it was the last second factor.
#[utoipa::path(
    delete,
    path = "/api/auth/passkeys/{id}",
    params(("id" = i64, Path, description = "Passkey id.")),
    request_body = ReauthBody,
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "The passkey was deleted.", body = OkResponse),
        (status = 401, description = "The caller is not signed in, or the session is older than fifteen minutes and `current_password` is missing or wrong."),
        (status = 429, description = "Too many wrong `current_password` attempts for this account; try again after the lockout."),
        (status = 404, description = "No such passkey for this user."),
        (status = 500, description = "The library could not be read or written."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn delete_passkey(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<ReauthBody>,
) -> Result<Json<OkResponse>, CallerRefusal> {
    let user = require_user(&state, &headers).await?;
    require_recent_portal_reauth(&state, &headers, user.id, body.current_password.as_deref())
        .await?;
    let library = state.library_snapshot().await;
    let ok = library
        .delete_webauthn_credential(user.id, id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if !ok {
        return Err(StatusCode::NOT_FOUND.into());
    }
    let _ = library
        .delete_elevated_operator_sessions_for_user(user.id)
        .await;
    Ok(Json(OkResponse::OK))
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// Whom a passkey sign-in is for: a named account, or nobody yet.
#[doc(hidden)]
pub struct LoginBegin {
    /// Login name or email of the account whose passkeys may answer. Absent
    /// or `null` lets any discoverable passkey of this library answer, and
    /// the one that does names the account.
    #[serde(default)]
    #[schema(example = "dana")]
    pub login: Option<String>,
}

/// Rate-limits and starts passkey sign-in, for a named account or, with no
/// `login`, for whichever account the passkey that answers belongs to.
///
/// A refusal does not say why, and counts toward the client's sign-in
/// throttle.
#[utoipa::path(
    post,
    path = "/api/auth/passkeys/login/begin",
    request_body = LoginBegin,
    responses(
        (status = 200, description = "WebAuthn request options.", body = PasskeyRequestOptions),
        (status = 400, description = "The daemon's origin is not a valid WebAuthn relying party (set `integrations.public_origin`)."),
        (status = 401, description = "No passkey sign-in for this name (`passkey_unavailable`): nobody has it, or the account is disabled or has no usable passkey.", body = crate::http_error::ErrorJson, example = json!({"error": "passkey_unavailable", "message": "No passkey sign-in for that name. Check the name, or sign in another way.", "status": 401})),
        (status = 429, description = "Too many failed attempts from this client; retry after `Retry-After` seconds.", body = crate::auth::LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
        (status = 500, description = "The library could not be read, or the challenge could not be stored."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn login_begin(
    State(state): State<Arc<AppState>>,
    ClientIp(client_key): ClientIp,
    headers: HeaderMap,
    Json(body): Json<LoginBegin>,
) -> Result<Response, StatusCode> {
    let auth = state.auth_snapshot().await;
    let attempt = match auth.begin_login_attempt(&client_key).await {
        Ok(attempt) => attempt,
        Err(retry_after) => {
            return Ok(crate::auth::too_many_requests(retry_after));
        }
    };
    let begun = match body.login {
        Some(login) => begin_named_login(&state, &headers, &login).await,
        None => begin_unnamed_login(&state, &headers).await,
    };
    match begun {
        Ok(json) => {
            // A challenge proves nothing, so the client's other failures stay.
            auth.withdraw_login_attempt(&attempt).await;
            Ok(json.into_response())
        }
        Err(StatusCode::UNAUTHORIZED) => Ok(no_passkey_sign_in()),
        Err(err) => {
            // A fault says nothing about who is asking.
            auth.withdraw_login_attempt(&attempt).await;
            Err(err)
        }
    }
}

/// Issues a login challenge any discoverable passkey of this library may
/// answer.
///
/// The answer depends on nothing stored, so it tells nobody which accounts
/// or passkeys exist.
///
/// # Errors
///
/// Returns 400 when the origin is not a valid WebAuthn relying party, and
/// 500 when the challenge cannot be made or stored.
async fn begin_unnamed_login(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Json<PasskeyRequestOptions>, StatusCode> {
    let webauthn = origin_webauthn(state, headers).await?;
    let (mut rcr, auth_state) = webauthn
        .start_discoverable_authentication()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    // The person pressed a button: a prompt, not an autofill suggestion.
    rcr.mediation = None;
    let challenge_id = Uuid::new_v4().to_string();
    let state_json =
        serde_json::to_string(&auth_state).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    state
        .library_snapshot()
        .await
        .insert_webauthn_challenge(
            &challenge_id,
            None,
            "login",
            &state_json,
            Utc::now() + ChronoDuration::minutes(5),
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    request_options(&challenge_id, &rcr)
}

/// The one answer to a passkey sign-in that cannot start, whether the name
/// is nobody's, the account is disabled or it has no passkey: anyone can ask,
/// so the reason would tell which names exist.
fn no_passkey_sign_in() -> Response {
    crate::auth::json_auth_error(
        StatusCode::UNAUTHORIZED,
        "passkey_unavailable",
        "No passkey sign-in for that name. Check the name, or sign in another way.",
    )
}

/// Issues a login challenge for an enabled user that already has passkeys.
///
/// # Arguments
///
/// * `state` - Daemon state for library + WebAuthn origin.
/// * `headers` - Request headers (Origin used when `public_origin` is unset).
/// * `login` - Login name or email from the SPA.
///
/// # Errors
///
/// Returns 401 when the user cannot start a ceremony, whatever the reason, or
/// 400/500 from WebAuthn origin construction.
async fn begin_named_login(
    state: &AppState,
    headers: &HeaderMap,
    login: &str,
) -> Result<Json<PasskeyRequestOptions>, StatusCode> {
    let library = state.library_snapshot().await;
    let user = match library
        .get_user_by_login_name(login)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    {
        Some(u) => u,
        None => library
            .get_user_by_email(login)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .ok_or(StatusCode::UNAUTHORIZED)?,
    };
    if matches!(user.status, UserStatus::Disabled) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let rows = library
        .list_webauthn_credentials(user.id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if rows.is_empty() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let passkeys: Vec<Passkey> = rows
        .iter()
        .filter_map(|row| serde_json::from_str(&row.passkey_json).ok())
        .collect();
    if passkeys.is_empty() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let webauthn = origin_webauthn(state, headers).await?;
    let (rcr, auth_state) = webauthn
        .start_passkey_authentication(&passkeys)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let challenge_id = Uuid::new_v4().to_string();
    let state_json =
        serde_json::to_string(&auth_state).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    library
        .insert_webauthn_challenge(
            &challenge_id,
            Some(user.id),
            "login",
            &state_json,
            Utc::now() + ChronoDuration::minutes(5),
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    request_options(&challenge_id, &rcr)
}

/// Rate-limits and finishes passkey sign-in: verifies the assertion, updates
/// the credential counter, and issues a portal session.
///
/// A sign-in begun with no `login` reads the account from the assertion's
/// user handle, and every way the passkey can fail to be that account's
/// answers the same 401. A refused attempt counts toward the client's
/// lockout.
#[utoipa::path(
    post,
    path = "/api/auth/passkeys/login/finish",
    request_body = AssertionFinish,
    responses(
        (status = 200, description = "Signed in; the response sets the portal session cookie.", body = PortalSessionIssued),
        (status = 400, description = "The challenge is unknown or expired, or the daemon's origin is not a valid WebAuthn relying party."),
        (status = 401, description = "The assertion does not verify, or the credential is not stored for the challenged user, or, when none was named, for the user its handle names."),
        (status = 403, description = "The user is disabled."),
        (status = 429, description = "Too many failed attempts from this client; retry after `Retry-After` seconds.", body = crate::auth::LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
        (status = 500, description = "The library could not be read or written."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn login_finish(
    State(state): State<Arc<AppState>>,
    ClientIp(client_key): ClientIp,
    headers: HeaderMap,
    Json(body): Json<AssertionFinish>,
) -> Result<Response, StatusCode> {
    let auth = state.auth_snapshot().await;
    let attempt = match auth.begin_login_attempt(&client_key).await {
        Ok(attempt) => attempt,
        Err(retry_after) => {
            return Ok(crate::auth::too_many_requests(retry_after));
        }
    };
    let finished = finish_login(&state, &auth, &client_key, &headers, &body).await;
    // Only this attempt is taken back: one's own passkey says nothing about
    // the client's misses against other accounts.
    if !matches!(&finished, Err(err) if err.is_client_error()) {
        auth.withdraw_login_attempt(&attempt).await;
    }
    finished
}

/// Finishes a passkey sign-in, issues its portal session and makes the
/// client known to the account.
///
/// # Errors
///
/// Returns 400 for an unknown or used challenge or an invalid origin, 401
/// for a passkey that does not verify or is not the account's, 403 for a
/// disabled user, and 500 on store errors.
async fn finish_login(
    state: &AppState,
    auth: &crate::auth::OperatorAuthState,
    client_key: &str,
    headers: &HeaderMap,
    body: &AssertionFinish,
) -> Result<Response, StatusCode> {
    let webauthn = origin_webauthn(state, headers).await?;
    let library = state.library_snapshot().await;
    let Some((named, state_json)) = library
        .take_webauthn_challenge(
            &body.challenge_id,
            "login",
            &bookclerk_library::ConsumeCallId::new(),
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    else {
        return Err(StatusCode::BAD_REQUEST);
    };
    let cred = &body.credential;
    let uid = match named {
        Some(uid) => {
            let auth_state: PasskeyAuthentication =
                serde_json::from_str(&state_json).map_err(|_| StatusCode::BAD_REQUEST)?;
            let result = webauthn
                .finish_passkey_authentication(cred, &auth_state)
                .map_err(|_| StatusCode::UNAUTHORIZED)?;
            let (row_id, passkey) =
                stored_passkey(&library, uid, &cred_id_b64(result.cred_id())).await?;
            store_passkey_use(&library, row_id, passkey, &result).await?;
            uid
        }
        None => {
            let auth_state: DiscoverableAuthentication =
                serde_json::from_str(&state_json).map_err(|_| StatusCode::BAD_REQUEST)?;
            // The assertion only claims an account; the passkey stored for
            // it must have signed the challenge.
            let claimed = claimed_passkey(cred.get_user_unique_id(), cred.get_credential_id())
                .ok_or(StatusCode::UNAUTHORIZED)?;
            let (row_id, passkey) =
                stored_passkey(&library, claimed.user_id, &claimed.credential_id).await?;
            let result = webauthn
                .finish_discoverable_authentication_v2(cred, auth_state, &passkey)
                .map_err(|_| StatusCode::UNAUTHORIZED)?;
            store_passkey_use(&library, row_id, passkey, &result).await?;
            claimed.user_id
        }
    };
    let user = library
        .get_user(uid)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if matches!(user.status, UserStatus::Disabled) {
        return Err(StatusCode::FORBIDDEN);
    }
    let res = issue_portal_session(state, &library, &user, headers, "passkey_login").await?;
    auth.remember_sign_in_client(SignInAccount::User(user.id), client_key)
        .await;
    Ok(res)
}

/// Reads the passkey `credential_id` stored for `user_id`, with its row id.
///
/// # Errors
///
/// Returns 401 when it is unknown or another user's, and 500 when it cannot
/// be read.
async fn stored_passkey(
    library: &LibraryStore,
    user_id: i64,
    credential_id: &str,
) -> Result<(i64, Passkey), StatusCode> {
    let (row_id, _, json) = library
        .get_webauthn_credential_by_cred_id(credential_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .filter(|(_, owner, _)| *owner == user_id)
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let passkey = serde_json::from_str(&json).map_err(|_| StatusCode::UNAUTHORIZED)?;
    Ok((row_id, passkey))
}

/// Advances a passkey's stored counter after a verified assertion.
///
/// # Errors
///
/// Returns 401 when the assertion is not that passkey's, and 500 when the
/// passkey cannot be written.
async fn store_passkey_use(
    library: &LibraryStore,
    row_id: i64,
    mut passkey: Passkey,
    result: &AuthenticationResult,
) -> Result<(), StatusCode> {
    if passkey.update_credential(result).is_none() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let updated = serde_json::to_string(&passkey).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    library
        .update_webauthn_credential(row_id, &updated)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

/// Starts Owner elevation; 403 unless the signed-in user is an Owner with passkeys.
#[utoipa::path(
    post,
    path = "/api/auth/passkeys/elevate/begin",
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "WebAuthn request options.", body = PasskeyRequestOptions),
        (status = 400, description = "The daemon's origin is not a valid WebAuthn relying party (set `integrations.public_origin`)."),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller is not an Owner."),
        (status = 404, description = "The caller has no passkeys."),
        (status = 500, description = "The library could not be read, or the challenge could not be stored."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn elevate_begin(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<PasskeyRequestOptions>, CallerRefusal> {
    let user = require_user(&state, &headers).await?;
    if user.role != UserRole::Owner {
        return Err(StatusCode::FORBIDDEN.into());
    }
    let library = state.library_snapshot().await;
    let rows = library
        .list_webauthn_credentials(user.id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if rows.is_empty() {
        return Err(StatusCode::NOT_FOUND.into());
    }
    let passkeys: Vec<Passkey> = rows
        .iter()
        .filter_map(|row| serde_json::from_str(&row.passkey_json).ok())
        .collect();
    let webauthn = origin_webauthn(&state, &headers).await?;
    let (rcr, auth_state) = webauthn
        .start_passkey_authentication(&passkeys)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let challenge_id = Uuid::new_v4().to_string();
    let state_json =
        serde_json::to_string(&auth_state).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    library
        .insert_webauthn_challenge(
            &challenge_id,
            Some(user.id),
            "elevate",
            &state_json,
            Utc::now() + ChronoDuration::minutes(5),
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(request_options(&challenge_id, &rcr)?)
}

/// Completes Owner elevation only when the assertion is user-verified.
#[utoipa::path(
    post,
    path = "/api/auth/passkeys/elevate/finish",
    request_body = AssertionFinish,
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "Elevated; the response sets a short-lived operator cookie.", body = Elevated),
        (status = 400, description = "The challenge is unknown or expired, or the daemon's origin is not a valid WebAuthn relying party."),
        (status = 401, description = "The caller is not signed in, the assertion does not verify or was not user-verified, or the credential is not the caller's."),
        (status = 403, description = "The caller is not an Owner, or the challenge was issued to another user."),
        (status = 500, description = "The library could not be read or written."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn elevate_finish(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<AssertionFinish>,
) -> Result<Response, CallerRefusal> {
    let user = require_user(&state, &headers).await?;
    if user.role != UserRole::Owner {
        return Err(StatusCode::FORBIDDEN.into());
    }
    let webauthn = origin_webauthn(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let Some((Some(uid), state_json)) = library
        .take_webauthn_challenge(
            &body.challenge_id,
            "elevate",
            &bookclerk_library::ConsumeCallId::new(),
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    else {
        return Err(StatusCode::BAD_REQUEST.into());
    };
    if uid != user.id {
        return Err(StatusCode::FORBIDDEN.into());
    }
    let auth_state: PasskeyAuthentication =
        serde_json::from_str(&state_json).map_err(|_| StatusCode::BAD_REQUEST)?;
    let cred = body.credential;
    let result = webauthn
        .finish_passkey_authentication(&cred, &auth_state)
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    if !result.user_verified() {
        return Err(StatusCode::UNAUTHORIZED.into());
    }
    let cred_id = cred_id_b64(result.cred_id());
    let Some((row_id, owner, json)) = library
        .get_webauthn_credential_by_cred_id(&cred_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    else {
        return Err(StatusCode::UNAUTHORIZED.into());
    };
    if owner != uid {
        return Err(StatusCode::UNAUTHORIZED.into());
    }
    let mut passkey: Passkey = serde_json::from_str(&json).map_err(|_| StatusCode::UNAUTHORIZED)?;
    if passkey.update_credential(&result).is_none() {
        return Err(StatusCode::UNAUTHORIZED.into());
    }
    let updated = serde_json::to_string(&passkey).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    library
        .update_webauthn_credential(row_id, &updated)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(issue_elevation(&state, &library, user.id, &headers).await?)
}

/// Starts a user-verified passkey step-up for `user_id` (its own challenge
/// `kind`, five minutes): the shared branch consent's fresh second factor. 404 when
/// the user has no passkey.
///
/// # Errors
///
/// Returns 404 without passkeys, 400 when the origin is not a valid
/// WebAuthn RP, and 500 on store errors.
#[doc(hidden)]
pub async fn begin_step_up(
    state: &AppState,
    headers: &HeaderMap,
    user_id: i64,
    kind: &str,
) -> Result<Json<PasskeyRequestOptions>, StatusCode> {
    let library = state.library_snapshot().await;
    let rows = library
        .list_webauthn_credentials(user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let passkeys: Vec<Passkey> = rows
        .iter()
        .filter_map(|row| serde_json::from_str(&row.passkey_json).ok())
        .collect();
    if passkeys.is_empty() {
        return Err(StatusCode::NOT_FOUND);
    }
    let webauthn = origin_webauthn(state, headers).await?;
    let (rcr, auth_state) = webauthn
        .start_passkey_authentication(&passkeys)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let challenge_id = Uuid::new_v4().to_string();
    let state_json =
        serde_json::to_string(&auth_state).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    library
        .insert_webauthn_challenge(
            &challenge_id,
            Some(user_id),
            kind,
            &state_json,
            Utc::now() + ChronoDuration::minutes(5),
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    request_options(&challenge_id, &rcr)
}

/// Completes a step-up begun with [`begin_step_up`]: the challenge is
/// consumed once, must be `user_id`'s, and the assertion must be
/// user-verified and from one of that user's passkeys.
///
/// # Errors
///
/// Returns 400 for an unknown or used challenge, 401 for an assertion that
/// does not verify, 403 for another user's challenge, and 500 on store
/// errors.
#[doc(hidden)]
pub async fn finish_step_up(
    state: &AppState,
    headers: &HeaderMap,
    user_id: i64,
    kind: &str,
    challenge_id: &str,
    credential: Value,
) -> Result<(), StatusCode> {
    let webauthn = origin_webauthn(state, headers).await?;
    let library = state.library_snapshot().await;
    let Some((Some(uid), state_json)) = library
        .take_webauthn_challenge(challenge_id, kind, &bookclerk_library::ConsumeCallId::new())
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    else {
        return Err(StatusCode::BAD_REQUEST);
    };
    if uid != user_id {
        return Err(StatusCode::FORBIDDEN);
    }
    let auth_state: PasskeyAuthentication =
        serde_json::from_str(&state_json).map_err(|_| StatusCode::BAD_REQUEST)?;
    let cred: PublicKeyCredential =
        serde_json::from_value(credential).map_err(|_| StatusCode::BAD_REQUEST)?;
    let result = webauthn
        .finish_passkey_authentication(&cred, &auth_state)
        .map_err(|_| StatusCode::UNAUTHORIZED)?;
    if !result.user_verified() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let cred_id = cred_id_b64(result.cred_id());
    let Some((row_id, owner, json)) = library
        .get_webauthn_credential_by_cred_id(&cred_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    if owner != uid {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let mut passkey: Passkey = serde_json::from_str(&json).map_err(|_| StatusCode::UNAUTHORIZED)?;
    if passkey.update_credential(&result).is_none() {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let updated = serde_json::to_string(&passkey).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    library
        .update_webauthn_credential(row_id, &updated)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use webauthn_authenticator_rs::softpasskey::SoftPasskey;
    use webauthn_authenticator_rs::WebauthnAuthenticator;

    #[test]
    fn user_uuid_is_stable() {
        assert_eq!(passkey_user_handle(1), passkey_user_handle(1));
        assert_ne!(passkey_user_handle(1), passkey_user_handle(2));
    }

    #[test]
    fn localhost_origin_builds() {
        assert!(build_webauthn("http://localhost:8787").is_ok());
        assert!(build_webauthn("https://bookclerk.example.com").is_ok());
    }

    #[test]
    fn loopback_ip_origin_does_not_build_until_rewritten() {
        assert!(build_webauthn("http://127.0.0.1:8787").is_err());
        assert!(build_webauthn("http://[::1]:8787").is_err());
        assert!(build_webauthn(&crate::origin::rewrite_loopback_host(
            "http://127.0.0.1:8787"
        ))
        .is_ok());
        assert!(build_webauthn(&crate::origin::rewrite_loopback_host("http://[::1]:8787")).is_ok());
    }

    /// Empty labels become `Passkey`; names are trimmed and capped at 80 characters.
    #[test]
    fn passkey_name_trims_and_falls_back() {
        assert_eq!(normalize_passkey_name(None), "Passkey");
        assert_eq!(normalize_passkey_name(Some("  ")), "Passkey");
        assert_eq!(normalize_passkey_name(Some(" Laptop ")), "Laptop");
        assert_eq!(normalize_passkey_name(Some(&"x".repeat(90))).len(), 80);
    }

    /// A full passkey ceremony against a software authenticator: register,
    /// store the credential as JSON the way the handlers do, then sign in
    /// with it and advance its counter.
    #[test]
    fn passkey_registers_and_authenticates_through_stored_json() {
        let origin = "https://bookclerk.test";
        let webauthn = build_webauthn(origin).expect("relying party builds");
        let url = Url::parse(origin).expect("origin parses");
        let mut authenticator = SoftPasskey::new(true);

        let (creation, registration) = webauthn
            .start_passkey_registration(passkey_user_handle(7), "owner", "Owner", None)
            .expect("registration starts");
        let registration: PasskeyRegistration = serde_json::from_str(
            &serde_json::to_string(&registration).expect("registration state serializes"),
        )
        .expect("registration state deserializes");
        let attestation = authenticator
            .do_registration(url.clone(), creation)
            .expect("authenticator registers");
        let passkey = webauthn
            .finish_passkey_registration(&attestation, &registration)
            .expect("registration verifies");
        let stored = serde_json::to_string(&passkey).expect("passkey serializes");
        let stored: Passkey = serde_json::from_str(&stored).expect("passkey deserializes");
        assert_eq!(
            cred_id_b64(stored.cred_id()),
            URL_SAFE_NO_PAD.encode(attestation.raw_id.as_ref() as &[u8])
        );

        let (request, authentication) = webauthn
            .start_passkey_authentication(std::slice::from_ref(&stored))
            .expect("authentication starts");
        let authentication: PasskeyAuthentication = serde_json::from_str(
            &serde_json::to_string(&authentication).expect("authentication state serializes"),
        )
        .expect("authentication state deserializes");
        let assertion = authenticator
            .do_authentication(url, request)
            .expect("authenticator signs");
        let result = webauthn
            .finish_passkey_authentication(&assertion, &authentication)
            .expect("assertion verifies");
        assert_eq!(cred_id_b64(result.cred_id()), cred_id_b64(stored.cred_id()));
        let mut stored = stored;
        assert_eq!(stored.update_credential(&result), Some(true));
    }

    /// A passkey, an in-flight sign-in challenge and the browser's assertion
    /// stored by webauthn-rs 0.5 still deserialize and verify, so existing
    /// passkeys and sign-ins started before an upgrade keep working.
    #[test]
    fn passkey_stored_by_webauthn_0_5_still_signs_in() {
        let fixture: Value =
            serde_json::from_str(include_str!("testdata/webauthn-0.5-passkey.json"))
                .expect("fixture parses");
        let mut passkey: Passkey =
            serde_json::from_value(fixture["passkey"].clone()).expect("0.5 passkey loads");
        let authentication: PasskeyAuthentication =
            serde_json::from_value(fixture["authentication_state"].clone())
                .expect("0.5 authentication state loads");
        let assertion: PublicKeyCredential =
            serde_json::from_value(fixture["assertion"].clone()).expect("0.5 assertion loads");

        let webauthn = build_webauthn("https://bookclerk.test").expect("relying party builds");
        let result = webauthn
            .finish_passkey_authentication(&assertion, &authentication)
            .expect("0.5 assertion verifies");
        assert_eq!(
            cred_id_b64(result.cred_id()),
            cred_id_b64(passkey.cred_id())
        );
        assert_eq!(passkey.update_credential(&result), Some(true));

        let restored: Passkey = serde_json::from_str(
            &serde_json::to_string(&passkey).expect("upgraded passkey serializes"),
        )
        .expect("upgraded passkey reloads");
        assert_eq!(
            cred_id_b64(restored.cred_id()),
            cred_id_b64(passkey.cred_id())
        );
    }

    #[test]
    fn normalize_rewrites_loopback_ips_to_localhost() {
        assert_eq!(
            crate::origin::rewrite_loopback_host("http://127.0.0.1:8787"),
            "http://localhost:8787"
        );
        assert_eq!(
            crate::origin::rewrite_loopback_host("http://[::1]:8787/"),
            "http://localhost:8787"
        );
        assert_eq!(
            crate::origin::rewrite_loopback_host("https://bookclerk.example.com"),
            "https://bookclerk.example.com"
        );
    }
}
