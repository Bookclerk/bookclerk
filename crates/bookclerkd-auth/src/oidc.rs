//! Minimal OIDC authorization server (auth code + PKCE) for Audiobookshelf.
//!
//! Tokens are always bound to a first-party User — never minted from the
//! operator token alone. Discovery lives at `/.well-known/openid-configuration`.
//!
//! One client is built in and never stored: `bookclerk-branch`, the public
//! client a joining branch signs in through (scope `node:enroll`, loopback
//! or https redirect URIs). Its authorize requests go to the SPA consent
//! page `/join/approve`, and its codes are redeemed only at
//! `POST /api/node/v1/enroll/oauth` (`crate::node_api::branch`), never at
//! the token endpoint. A second, `bookclerk-clerk` (scope
//! `library:member`), is how a clerk signs in as a person: its
//! requests go to `/clerk/approve` and its codes are redeemed only at
//! `POST /api/clerk/v1/token` (`crate::node_api::clerk`).

use crate::openapi::{Access, RouteGroup};
use std::sync::Arc;
use utoipa_axum::{router::OpenApiRouter, routes};

use axum::extract::rejection::FormRejection;
use axum::extract::{Path, Query, RawQuery, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Form, Json};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use bookclerk_library::{
    hash_token, NewOidcRefreshGrant, OidcAuthCode, OidcRefreshGrant, OidcRefreshToken,
};
use chrono::{Duration as ChronoDuration, Utc};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use url::{Position, Url};

use crate::api::AppState;
use crate::auth::{constant_time_eq, PORTAL_SESSION_COOKIE};

/// Access-token and ID-token lifetime in seconds (1 hour).
#[doc(hidden)]
pub const ACCESS_TTL_SECS: i64 = 3600;
/// Refresh-token lifetime in days, counted again from each use; only the
/// hash is stored.
pub const REFRESH_TTL_DAYS: i64 = 30;
/// Authorization-code lifetime in seconds; codes are single-use.
#[doc(hidden)]
pub const CODE_TTL_SECS: i64 = 300;

/// Discovery, authorize, token, userinfo and revoke (public: the protocol
/// authenticates its own callers), then client admin (operator or Owner).
///
/// # Returns
///
/// The two groups, protocol first.
// Out of line so it is optimized apart from `api::route_groups`.
#[inline(never)]
#[doc(hidden)]
pub fn route_groups() -> Vec<RouteGroup> {
    let protocol = OpenApiRouter::new()
        .routes(routes!(openid_configuration))
        .routes(routes!(authorize, authorize_consent))
        .routes(routes!(token))
        .routes(routes!(userinfo))
        .routes(routes!(revoke));
    // An Owner may read the clients; changing them needs the operator
    // (or an elevated Owner), since a client can sign people in elsewhere.
    let read = OpenApiRouter::new().routes(routes!(list_clients));
    let admin = OpenApiRouter::new()
        .routes(routes!(create_client))
        .routes(routes!(update_client, delete_client))
        .routes(routes!(rotate_client_secret));
    vec![
        RouteGroup::new(protocol, Access::Public),
        RouteGroup::new(read, Access::OperatorOrOwner),
        RouteGroup::new(admin, Access::Operator),
    ]
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// OIDC discovery document served at `/.well-known/openid-configuration`.
#[doc(hidden)]
pub struct DiscoveryDocument {
    /// Issuer origin used as `iss` in minted JWTs (`public_origin` or loopback).
    #[schema(example = "https://books.example.com")]
    issuer: String,
    /// Absolute URL of the authorization endpoint (`/oidc/authorize`).
    #[schema(example = "https://books.example.com/oidc/authorize")]
    authorization_endpoint: String,
    /// Absolute URL of the token endpoint (`/oidc/token`).
    #[schema(example = "https://books.example.com/oidc/token")]
    token_endpoint: String,
    /// Absolute URL of the userinfo endpoint (`/oidc/userinfo`).
    #[schema(example = "https://books.example.com/oidc/userinfo")]
    userinfo_endpoint: String,
    /// Absolute URL of the refresh-token revocation endpoint (`/oidc/revoke`).
    #[schema(example = "https://books.example.com/oidc/revoke")]
    revocation_endpoint: String,
    /// Supported `response_type` values; this server only issues `code`.
    #[schema(example = json!(["code"]))]
    response_types_supported: &'static [&'static str],
    /// Supported token grants: `authorization_code` and `refresh_token`.
    #[schema(example = json!(["authorization_code", "refresh_token"]))]
    grant_types_supported: &'static [&'static str],
    /// PKCE methods; only S256 is accepted (`plain` is rejected).
    #[schema(example = json!(["S256"]))]
    code_challenge_methods_supported: &'static [&'static str],
    /// Scopes advertised to clients (`openid`, `profile`, and `email`).
    #[schema(example = json!(["openid", "profile", "email"]))]
    scopes_supported: &'static [&'static str],
    /// Subject identifier types; only public (stable user id) is used.
    #[schema(example = json!(["public"]))]
    subject_types_supported: &'static [&'static str],
    /// ID-token signing algorithms; tokens are HS256 with a derived key.
    #[schema(example = json!(["HS256"]))]
    id_token_signing_alg_values_supported: &'static [&'static str],
    /// Client auth methods: public PKCE (`none`) or `client_secret_post`.
    #[schema(example = json!(["none", "client_secret_post"]))]
    token_endpoint_auth_methods_supported: &'static [&'static str],
}

/// Serves the OIDC discovery document for registered clients.
#[utoipa::path(
    get,
    path = "/.well-known/openid-configuration",
    responses(
        (status = 200, description = "The OIDC discovery document.", body = DiscoveryDocument),
    ),
)]
#[doc(hidden)]
pub async fn openid_configuration(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Json<DiscoveryDocument> {
    let issuer = issuer_base(&state, Some(&headers)).await;
    Json(DiscoveryDocument {
        issuer: issuer.clone(),
        authorization_endpoint: format!("{issuer}/oidc/authorize"),
        token_endpoint: format!("{issuer}/oidc/token"),
        userinfo_endpoint: format!("{issuer}/oidc/userinfo"),
        revocation_endpoint: format!("{issuer}/oidc/revoke"),
        response_types_supported: &["code"],
        grant_types_supported: &["authorization_code", "refresh_token"],
        code_challenge_methods_supported: &["S256"],
        scopes_supported: &["openid", "profile", "email"],
        subject_types_supported: &["public"],
        id_token_signing_alg_values_supported: &["HS256"],
        token_endpoint_auth_methods_supported: &["none", "client_secret_post"],
    })
}

#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
/// Query parameters for `GET /oidc/authorize` (authorization-code + PKCE).
pub struct AuthorizeQuery {
    /// Registered OIDC client id (must exist in the library store).
    pub client_id: String,
    /// Redirect URI; must match a URI registered for the client.
    pub redirect_uri: String,
    /// OAuth `response_type`; only `code` is accepted.
    pub response_type: String,
    /// Space-separated scopes; defaults to `openid profile` when omitted.
    pub scope: Option<String>,
    /// Opaque CSRF value echoed back on the redirect.
    pub state: Option<String>,
    /// PKCE S256 challenge (base64url SHA-256 of the verifier).
    pub code_challenge: String,
    /// PKCE method; omitted is treated as `plain` and then rejected.
    pub code_challenge_method: Option<String>,
}

/// Starts the authorization-code flow; unauthenticated users are sent to SPA login.
#[utoipa::path(
    get,
    path = "/oidc/authorize",
    params(AuthorizeQuery),
    responses(
        (status = 303, description = "A `bookclerk-branch` request is sent to the SPA consent page `/join/approve`, and a `bookclerk-clerk` request to `/clerk/approve`."),
        (status = 307, description = "Redirects to sign-in (no user session) or to the client with a code."),
        (status = 400, description = "The request is invalid. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body. A query string that cannot be parsed gets a plain-text line.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
            (String = "text/plain", example = json!("Failed to deserialize query string: missing field `client_id`")),
        )),
        (status = 403, description = "An operator token was sent, or the user is disabled. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 500, description = "The client or the session could not be read, or the code could not be stored. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn authorize(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
    Query(q): Query<AuthorizeQuery>,
) -> Result<Response, StatusCode> {
    if q.client_id == bookclerk_node_proto::BRANCH_CLIENT_ID {
        return branch_authorize(raw.as_deref().unwrap_or(""));
    }
    if q.client_id == bookclerk_node_proto::CLERK_CLIENT_ID {
        return clerk_authorize(raw.as_deref().unwrap_or(""));
    }
    validate_authorize_request(&state, &q).await?;
    let Some(caller) = require_user_session(&state, &headers).await? else {
        // Operator token alone is not enough — send to SPA login.
        let next = format!(
            "/oidc/authorize?{}",
            serde_urlencoded_query(&q).unwrap_or_default()
        );
        return Ok(
            Redirect::temporary(&format!("/?next={}", urlencoding_encode(&next))).into_response(),
        );
    };
    issue_code_redirect(&state, caller, &q).await
}

/// A `bookclerk-branch` authorize request: checked here (a malformed one is
/// 400 and never redirects), then sent to the SPA consent page, which signs
/// the user in and asks before any code is issued.
///
/// # Errors
///
/// Returns the HTTP status the route answers with when the caller is not allowed, the request is malformed or the store fails.
#[doc(hidden)]
pub fn branch_authorize(raw: &str) -> Result<Response, StatusCode> {
    let params = crate::node_api::branch::parse_branch_query(raw).ok_or(StatusCode::BAD_REQUEST)?;
    if crate::node_api::branch::branch_request_problem(&params).is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(Redirect::to(&format!("/join/approve?{raw}")).into_response())
}

/// A `bookclerk-clerk` authorize request: checked here (a malformed one is
/// 400 and never redirects), then sent to the SPA consent page, which signs
/// the user in and asks before any code is issued.
///
/// # Errors
///
/// Returns the HTTP status the route answers with when the caller is not allowed, the request is malformed or the store fails.
#[doc(hidden)]
pub fn clerk_authorize(raw: &str) -> Result<Response, StatusCode> {
    let params = crate::node_api::clerk::parse_clerk_query(raw).ok_or(StatusCode::BAD_REQUEST)?;
    if crate::node_api::clerk::clerk_request_problem(&params).is_some() {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(Redirect::to(&format!("/clerk/approve?{raw}")).into_response())
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// Form body for `POST /oidc/authorize` after the user grants or denies consent.
pub struct ConsentBody {
    /// Registered OIDC client id (must exist in the library store).
    #[schema(example = "audiobookshelf")]
    pub client_id: String,
    /// Redirect URI; must match a URI registered for the client.
    #[schema(example = "https://abs.example.com/auth/openid/callback")]
    pub redirect_uri: String,
    /// OAuth `response_type`; only `code` is accepted.
    #[schema(example = "code")]
    pub response_type: String,
    /// Space-separated scopes; defaults to `openid profile` when omitted.
    #[schema(example = "openid profile email")]
    pub scope: Option<String>,
    /// Opaque CSRF value echoed back on the redirect.
    #[schema(example = "c3RhdGUtOGY2ZTJkMWE")]
    pub state: Option<String>,
    /// PKCE S256 challenge (base64url SHA-256 of the verifier).
    #[schema(example = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM")]
    pub code_challenge: String,
    /// PKCE method; omitted is treated as `plain` and then rejected.
    #[schema(example = "S256")]
    pub code_challenge_method: Option<String>,
    /// `deny` aborts with `access_denied`; any other value proceeds to issue a code.
    #[schema(example = "allow")]
    pub consent: Option<String>,
}

/// Completes consent: deny redirects with `access_denied`, grant issues a code.
#[utoipa::path(
    post,
    path = "/oidc/authorize",
    request_body(content = ConsentBody, content_type = "application/x-www-form-urlencoded"),
    security(("portalSession" = [])),
    responses(
        (status = 307, description = "Redirects to the client with a code or `access_denied`."),
        (status = 400, description = "The request is invalid. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 401, description = "The caller is not signed in. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 403, description = "An operator token was sent, or the user is disabled. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
        (status = 500, description = "The client or the session could not be read, or the code could not be stored. Browsers get an HTML page; a request that asks for JSON (`Accept` or `Content-Type`) gets the standard error body.", content(
            (crate::http_error::ErrorJson = "application/json"),
            (String = "text/html"),
        )),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn authorize_consent(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Form(body): Form<ConsentBody>,
) -> Result<Response, StatusCode> {
    let q = AuthorizeQuery {
        client_id: body.client_id,
        redirect_uri: body.redirect_uri,
        response_type: body.response_type,
        scope: body.scope,
        state: body.state,
        code_challenge: body.code_challenge,
        code_challenge_method: body.code_challenge_method,
    };
    validate_authorize_request(&state, &q).await?;
    if body.consent.as_deref() == Some("deny") {
        return redirect_error(&q.redirect_uri, q.state.as_deref(), "access_denied");
    }
    let Some(caller) = require_user_session(&state, &headers).await? else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    issue_code_redirect(&state, caller, &q).await
}

/// Rejects non-`code` responses, non-S256 PKCE, unknown clients, or unregistered redirects.
///
/// # Errors
///
/// Returns the HTTP status the route answers with when the caller is not allowed, the request is malformed or the store fails.
#[doc(hidden)]
pub async fn validate_authorize_request(
    state: &AppState,
    q: &AuthorizeQuery,
) -> Result<(), StatusCode> {
    if q.response_type != "code" {
        return Err(StatusCode::BAD_REQUEST);
    }
    let method = q.code_challenge_method.as_deref().unwrap_or("plain");
    if method != "S256" {
        return Err(StatusCode::BAD_REQUEST);
    }
    let library = state.library_snapshot().await;
    let Some(client) = library
        .get_oidc_client(&q.client_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    else {
        return Err(StatusCode::BAD_REQUEST);
    };
    if !client.enabled {
        return Err(StatusCode::BAD_REQUEST);
    }
    if !client.redirect_uris.iter().any(|u| u == &q.redirect_uri) {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(())
}

/// Persists a hashed one-time code and redirects the RP with `code` (and `state`).
///
/// # Errors
///
/// Returns the HTTP status the route answers with when the caller is not allowed, the request is malformed or the store fails.
#[doc(hidden)]
pub async fn issue_code_redirect(
    state: &AppState,
    caller: SignedInUser,
    q: &AuthorizeQuery,
) -> Result<Response, StatusCode> {
    let SignedInUser {
        user_id,
        session_id,
    } = caller;
    let library = state.library_snapshot().await;
    let client = library
        .get_oidc_client(&q.client_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::BAD_REQUEST)?;
    let requested = q
        .scope
        .clone()
        .unwrap_or_else(|| String::from("openid profile"));
    let scope = intersect_scopes(&requested, &client.allowed_scopes);
    let code = Uuid::new_v4().to_string();
    let expires = Utc::now() + ChronoDuration::seconds(CODE_TTL_SECS);
    let stored = library
        .insert_oidc_auth_code(
            &hash_token(&code),
            OidcAuthCode {
                client_id: q.client_id.clone(),
                user_id,
                redirect_uri: q.redirect_uri.clone(),
                code_challenge: q.code_challenge.clone(),
                code_challenge_method: q
                    .code_challenge_method
                    .clone()
                    .unwrap_or_else(|| String::from("S256")),
                scope,
                session_id: Some(session_id),
            },
            expires,
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if !stored {
        // They signed out while this request ran.
        return Err(StatusCode::UNAUTHORIZED);
    }
    let _ = library
        .insert_security_audit_event(
            &format!("user:{user_id}"),
            "oidc_authorize",
            Some(&format!(r#"{{"client_id":"{}"}}"#, q.client_id)),
        )
        .await;
    client_redirect(&q.redirect_uri, q.state.as_deref(), ("code", &code))
}

/// Sends the browser back to the client with one answer (`code` or `error`)
/// and the client's own `state`.
///
/// `state` comes from whoever built the authorize link, so it is encoded as
/// one value: it cannot add a second `code` or `error`, or a fragment. A
/// query the redirect URI already has is kept (RFC 6749 section 3.1.2).
///
/// # Errors
///
/// 400 when `redirect_uri` is not an absolute URL.
fn client_redirect(
    redirect_uri: &str,
    state: Option<&str>,
    (name, value): (&str, &str),
) -> Result<Response, StatusCode> {
    let mut to = Url::parse(redirect_uri).map_err(|_| StatusCode::BAD_REQUEST)?;
    {
        let mut query = to.query_pairs_mut();
        query.append_pair(name, value);
        if let Some(state) = state {
            query.append_pair("state", state);
        }
    }
    Ok(Redirect::temporary(to.as_str()).into_response())
}

/// The person an authorize request acts for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub struct SignedInUser {
    /// Their `users.id`.
    pub user_id: i64,
    /// The `portal_sessions.id` they are signed in through, which what
    /// they approve ends with.
    pub session_id: i64,
}

/// Require a **User** portal session. Operator bearer/session alone → None / reject.
/// Disabled users are rejected (same as cookie `/api/*` paths).
///
/// # Errors
///
/// Returns the HTTP status the route answers with when the caller is not allowed, the request is malformed or the store fails.
#[doc(hidden)]
pub async fn require_user_session(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Option<SignedInUser>, StatusCode> {
    // Explicitly reject operator-only credentials for user token minting.
    let auth = state.auth_snapshot().await;
    if auth.enabled {
        if let Some(token) = bearer_token(headers) {
            if auth.token_matches(token) {
                return Err(StatusCode::FORBIDDEN);
            }
        }
    }
    let library = state.library_snapshot().await;
    let Some(raw) = cookie_value(headers, PORTAL_SESSION_COOKIE) else {
        return Ok(None);
    };
    let session_hash = hash_token(&raw);
    let identity = library
        .get_portal_session_identity(&session_hash)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let Some(identity) = identity else {
        return Ok(None);
    };
    let Some(session_id) = library
        .portal_session_id(&session_hash)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    else {
        return Ok(None);
    };
    let Some(user_id) = identity.user_id else {
        return Ok(None);
    };
    let user = library
        .get_user(user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if matches!(user.status, bookclerk_library::UserStatus::Disabled) {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(Some(SignedInUser {
        user_id,
        session_id,
    }))
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// `application/x-www-form-urlencoded` body for `POST /oidc/token`.
pub struct TokenForm {
    /// Grant: `authorization_code` or `refresh_token`; anything else is 400.
    #[schema(example = "authorization_code")]
    pub grant_type: String,
    /// Authorization code from the redirect (`authorization_code` grant).
    #[schema(example = "0e5d3f8a-6b2c-4d1e-9f7a-3c4b5d6e7f80")]
    pub code: Option<String>,
    /// Must match the URI bound to the consumed authorization code.
    #[schema(example = "https://abs.example.com/auth/openid/callback")]
    pub redirect_uri: Option<String>,
    /// Client id; required for code exchange, optional (but checked) on refresh.
    #[schema(example = "audiobookshelf")]
    pub client_id: Option<String>,
    /// Client secret for confidential clients (`client_secret_post`).
    #[schema(example = "u7Vb2xK9qR4sT1wY6zA3cD8eF0gH5jL2mN7pQ1rS4tU")]
    pub client_secret: Option<String>,
    /// PKCE verifier; SHA-256 must match the stored challenge.
    #[schema(example = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk")]
    pub code_verifier: Option<String>,
    /// Refresh token to use (`refresh_token` grant). It works once: the answer
    /// carries the one that replaces it.
    #[schema(example = "9a8b7c6d5e4f4a3b8c2d1e0f9a8b7c6d.1f2e3d4c5b6a49788695a4b3c2d1e0f9")]
    pub refresh_token: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// Successful token-endpoint JSON (access, optional refresh, and ID tokens).
#[doc(hidden)]
pub struct TokenResponse {
    /// HS256 JWT access token bound to the User (`token_use=access`).
    #[schema(
        example = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiI3IiwidG9rZW5fdXNlIjoiYWNjZXNzIn0.3x9Y…"
    )]
    access_token: String,
    /// Always `Bearer` for this server.
    #[schema(example = "Bearer")]
    token_type: &'static str,
    /// Access-token lifetime in seconds (same as [`ACCESS_TTL_SECS`]).
    #[schema(example = 3600)]
    expires_in: i64,
    /// Opaque refresh token when the client is allowed to receive one. Each
    /// use replaces it; using a replaced one ends the grant.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "9a8b7c6d5e4f4a3b8c2d1e0f9a8b7c6d.1f2e3d4c5b6a49788695a4b3c2d1e0f9")]
    refresh_token: Option<String>,
    /// HS256 ID token; profile/email claims follow the granted scope.
    #[schema(
        example = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiI3IiwibmFtZSI6IkRhbmEgUmVhZGVyIn0.Q2r8…"
    )]
    id_token: String,
    /// Space-separated scopes granted to this token pair.
    #[schema(example = "openid profile email")]
    scope: String,
}

/// Dispatches token grants. Every refusal is an RFC 6749 §5.2 JSON body
/// ([`TokenError`]), never the branded error page, so a client library can
/// tell `invalid_grant` from `invalid_client`.
#[utoipa::path(
    post,
    path = "/oidc/token",
    request_body(content = TokenForm, content_type = "application/x-www-form-urlencoded"),
    responses(
        (status = 200, description = "Tokens.", body = TokenResponse),
        (status = 400, description = "The request is malformed (`invalid_request`), the code, refresh token or PKCE verifier is invalid, expired or already used (a refresh token used twice ends its whole grant), or the token's user is disabled (`invalid_grant`), or the grant type is not supported (`unsupported_grant_type`).", body = TokenError, examples(
            ("invalid_request" = (summary = "A required parameter is missing.", value = json!({"error": "invalid_request", "error_description": "The code parameter is missing."}))),
            ("invalid_grant" = (summary = "The code was already used or has expired.", value = json!({"error": "invalid_grant", "error_description": "The authorization code is invalid, expired or already used."}))),
            ("unsupported_grant_type" = (summary = "The grant type is not supported.", value = json!({"error": "unsupported_grant_type", "error_description": "Only authorization_code and refresh_token are supported."}))),
        )),
        (status = 401, description = "The client is unknown or disabled, or its secret is wrong (`invalid_client`).", body = TokenError, example = json!({"error": "invalid_client", "error_description": "The client could not be authenticated."})),
        (status = 500, description = "The code, the token or the user could not be read or stored (`server_error`).", body = TokenError, example = json!({"error": "server_error", "error_description": "The token could not be issued. Try again."})),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn token(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    form: Result<Form<TokenForm>, FormRejection>,
) -> Result<Json<TokenResponse>, TokenError> {
    let Ok(Form(form)) = form else {
        return Err(TokenError::invalid_request(
            "The body must be an application/x-www-form-urlencoded form with a grant_type.",
        ));
    };
    match form.grant_type.as_str() {
        "authorization_code" => token_authorization_code(&state, &headers, &form).await,
        "refresh_token" => token_refresh(&state, &headers, &form).await,
        // RFC 6749 section 3.2: an empty parameter counts as omitted.
        "" => Err(TokenError::invalid_request("The grant_type is required.")),
        _ => Err(TokenError::new(
            TokenErrorCode::UnsupportedGrantType,
            "Only authorization_code and refresh_token are supported.",
        )),
    }
}

/// Exchanges a one-time code after PKCE and optional client-secret checks.
///
/// # Errors
///
/// Returns the [`TokenError`] RFC 6749 §5.2 names for the failure.
#[doc(hidden)]
pub async fn token_authorization_code(
    state: &AppState,
    headers: &HeaderMap,
    form: &TokenForm,
) -> Result<Json<TokenResponse>, TokenError> {
    let code = form
        .code
        .as_deref()
        .ok_or_else(|| TokenError::invalid_request("The code parameter is missing."))?;
    let redirect_uri = form
        .redirect_uri
        .as_deref()
        .ok_or_else(|| TokenError::invalid_request("The redirect_uri parameter is missing."))?;
    let client_id = form
        .client_id
        .as_deref()
        .ok_or_else(|| TokenError::invalid_request("The client_id parameter is missing."))?;
    // A branch's code is redeemed only at the node API's enroll/oauth, a
    // clerk sign-in's only at the library card route, and a player app's
    // only at the player API's callback.
    if is_built_in_client_id(client_id) {
        return Err(TokenError::invalid_client());
    }
    let verifier = form
        .code_verifier
        .as_deref()
        .ok_or_else(|| TokenError::invalid_request("The code_verifier parameter is missing."))?;
    let library = state.library_snapshot().await;
    let client = library
        .get_oidc_client(client_id)
        .await
        .map_err(|_| TokenError::server_error())?
        .ok_or_else(TokenError::invalid_client)?;
    if !client.enabled {
        return Err(TokenError::invalid_client());
    }
    if let Some(secret_hash) = &client.client_secret_hash {
        let provided = form.client_secret.as_deref().unwrap_or("");
        if !constant_time_eq(hash_token(provided).as_bytes(), secret_hash.as_bytes()) {
            return Err(TokenError::invalid_client());
        }
    }
    let Some(granted) = library
        .consume_oidc_auth_code(&hash_token(code))
        .await
        .map_err(|_| TokenError::server_error())?
    else {
        return Err(TokenError::new(
            TokenErrorCode::InvalidGrant,
            "The authorization code is invalid, expired or already used.",
        ));
    };
    if granted.client_id != client_id || granted.redirect_uri != redirect_uri {
        return Err(TokenError::new(
            TokenErrorCode::InvalidGrant,
            "The authorization code was issued to another client or redirect URI.",
        ));
    }
    if granted.code_challenge_method != "S256"
        || pkce_s256_challenge(verifier) != granted.code_challenge
    {
        return Err(TokenError::new(
            TokenErrorCode::InvalidGrant,
            "The code verifier does not match the code challenge.",
        ));
    }
    mint_tokens(
        state,
        headers,
        &Grant {
            client_id,
            user_id: granted.user_id,
            scope: &granted.scope,
            refresh: Refresh::New {
                session_id: granted.session_id,
            },
        },
    )
    .await
}

/// The refusal for a refresh token that does not work, whatever the reason.
fn refresh_token_refused() -> TokenError {
    TokenError::new(
        TokenErrorCode::InvalidGrant,
        "The refresh token is invalid, expired, revoked or already used.",
    )
}

/// Ends a grant whose refresh token was presented a second time.
///
/// The client and somebody else both hold tokens of it, and nothing tells
/// them apart, so neither keeps it (RFC 9700 section 4.14.2).
///
/// # Returns
///
/// The refusal for the caller; `server_error` when the grant could not be
/// ended, so the caller tries again.
async fn end_replayed_grant(
    library: &bookclerk_library::LibraryStore,
    grant_hash: &str,
    client_id: &str,
    user_id: i64,
) -> TokenError {
    match library.revoke_oidc_refresh_grant(grant_hash).await {
        Ok(true) => {
            tracing::warn!(
                user_id,
                client_id,
                "a used OpenID refresh token was presented again; its grant was ended"
            );
            let detail = serde_json::json!({ "client_id": client_id }).to_string();
            let _ = library
                .insert_security_audit_event(
                    &format!("user:{user_id}"),
                    "oidc_refresh_token_reused",
                    Some(&detail),
                )
                .await;
        }
        // It ended before this could end it.
        Ok(false) => {}
        Err(_) => return TokenError::server_error(),
    }
    refresh_token_refused()
}

/// Issues a new token pair for a refresh token and replaces it
/// (confidential clients authenticate again). A token that was replaced
/// before ends its whole grant.
///
/// # Errors
///
/// Returns the [`TokenError`] RFC 6749 §5.2 names for the failure.
#[doc(hidden)]
pub async fn token_refresh(
    state: &AppState,
    headers: &HeaderMap,
    form: &TokenForm,
) -> Result<Json<TokenResponse>, TokenError> {
    let refresh = form
        .refresh_token
        .as_deref()
        .ok_or_else(|| TokenError::invalid_request("The refresh_token parameter is missing."))?;
    let used = OidcRefreshToken::parse(refresh).ok_or_else(refresh_token_refused)?;
    let library = state.library_snapshot().await;
    let Some(OidcRefreshGrant {
        client_id,
        user_id,
        scope,
        token_hash,
    }) = library
        .get_oidc_refresh_grant(&used.grant_hash())
        .await
        .map_err(|_| TokenError::server_error())?
    else {
        return Err(refresh_token_refused());
    };
    if let Some(req_client) = form.client_id.as_deref() {
        if req_client != client_id {
            return Err(TokenError::new(
                TokenErrorCode::InvalidGrant,
                "The refresh token was issued to another client.",
            ));
        }
    }
    // Confidential clients must present client_secret on refresh (client_secret_post).
    let client = library
        .get_oidc_client(&client_id)
        .await
        .map_err(|_| TokenError::server_error())?
        .ok_or_else(TokenError::invalid_client)?;
    if !client.enabled {
        return Err(TokenError::invalid_client());
    }
    if !client.issue_refresh_token {
        return Err(TokenError::new(
            TokenErrorCode::InvalidGrant,
            "This client is not allowed refresh tokens.",
        ));
    }
    if let Some(secret_hash) = &client.client_secret_hash {
        let provided = form.client_secret.as_deref().unwrap_or("");
        if !constant_time_eq(hash_token(provided).as_bytes(), secret_hash.as_bytes()) {
            return Err(TokenError::invalid_client());
        }
    }
    if !constant_time_eq(used.token_hash().as_bytes(), token_hash.as_bytes()) {
        return Err(end_replayed_grant(&library, &used.grant_hash(), &client_id, user_id).await);
    }
    mint_tokens(
        state,
        headers,
        &Grant {
            client_id: &client_id,
            user_id,
            scope: &scope,
            refresh: Refresh::Replace(&used),
        },
    )
    .await
}

/// What to mint tokens for.
struct Grant<'a> {
    /// The client receiving them.
    client_id: &'a str,
    /// The person they sign in.
    user_id: i64,
    /// The scopes granted, separated by spaces.
    scope: &'a str,
    /// Where the refresh token belongs.
    refresh: Refresh<'a>,
}

/// How a token response's refresh token is stored.
enum Refresh<'a> {
    /// As the first token of a new grant.
    New {
        /// The `portal_sessions.id` it was approved in, if any.
        session_id: Option<i64>,
    },
    /// In place of the token being used, in the same grant.
    Replace(&'a OidcRefreshToken),
}

/// Signs access/ID JWTs and, for a client that gets one, stores a refresh
/// token's hash.
///
/// # Errors
///
/// `invalid_client` when the client is gone or disabled, `invalid_grant`
/// when the user is gone or disabled or another request used the refresh
/// token first, and `server_error` when a read, the
/// signing or the refresh token's write fails.
async fn mint_tokens(
    state: &AppState,
    headers: &HeaderMap,
    grant: &Grant<'_>,
) -> Result<Json<TokenResponse>, TokenError> {
    let Grant {
        client_id,
        user_id,
        scope,
        ref refresh,
    } = *grant;
    let library = state.library_snapshot().await;
    let client = library
        .get_oidc_client(client_id)
        .await
        .map_err(|_| TokenError::server_error())?
        .ok_or_else(TokenError::invalid_client)?;
    if !client.enabled {
        return Err(TokenError::invalid_client());
    }
    let user = library
        .get_user(user_id)
        .await
        .map_err(|_| TokenError::server_error())?
        .filter(|user| !matches!(user.status, bookclerk_library::UserStatus::Disabled))
        .ok_or_else(|| {
            TokenError::new(
                TokenErrorCode::InvalidGrant,
                "The grant's user no longer exists or is disabled.",
            )
        })?;
    let issuer = issuer_base(state, Some(headers)).await;
    let hmac_key = signing_key(state).await;
    let now = Utc::now().timestamp();
    let access = sign_jwt(
        &hmac_key,
        &serde_json::json!({
            "iss": issuer,
            "sub": user_id.to_string(),
            "aud": client_id,
            "iat": now,
            "exp": now + ACCESS_TTL_SECS,
            "scope": scope,
            "token_use": "access",
        }),
    )
    .map_err(|_| TokenError::server_error())?;
    let mut id_claims = serde_json::json!({
        "iss": issuer,
        "sub": user_id.to_string(),
        "aud": client_id,
        "iat": now,
        "exp": now + ACCESS_TTL_SECS,
    });
    let profile = UserinfoResponse::for_user(user_id.to_string(), &user, scope);
    let profile = serde_json::to_value(&profile).map_err(|_| TokenError::server_error())?;
    if let (Some(claims), serde_json::Value::Object(profile)) = (id_claims.as_object_mut(), profile)
    {
        claims.extend(profile);
    }
    let id_token = sign_jwt(&hmac_key, &id_claims).map_err(|_| TokenError::server_error())?;
    let refresh_token = if client.issue_refresh_token {
        let expires_at = Utc::now() + ChronoDuration::days(REFRESH_TTL_DAYS);
        let next = match refresh {
            Refresh::New { session_id } => {
                let next = OidcRefreshToken::new_grant();
                let stored = library
                    .insert_oidc_refresh_grant(&NewOidcRefreshGrant {
                        grant_hash: &next.grant_hash(),
                        token_hash: &next.token_hash(),
                        client_id,
                        user_id,
                        session_id: *session_id,
                        scope,
                        expires_at,
                    })
                    .await
                    .map_err(|_| TokenError::server_error())?;
                if !stored {
                    return Err(TokenError::new(
                        TokenErrorCode::InvalidGrant,
                        "The person signed out before the code was used.",
                    ));
                }
                next
            }
            Refresh::Replace(used) => {
                let next = used.successor();
                let replaced = library
                    .rotate_oidc_refresh_token(
                        &used.grant_hash(),
                        &used.token_hash(),
                        &next.token_hash(),
                        expires_at,
                    )
                    .await
                    .map_err(|_| TokenError::server_error())?;
                if !replaced {
                    // Another request used the same token first, or the
                    // grant ended meanwhile.
                    return Err(end_replayed_grant(
                        &library,
                        &used.grant_hash(),
                        client_id,
                        user_id,
                    )
                    .await);
                }
                next
            }
        };
        Some(next.expose().to_owned())
    } else {
        None
    };
    Ok(Json(TokenResponse {
        access_token: access,
        token_type: "Bearer",
        expires_in: ACCESS_TTL_SECS,
        refresh_token,
        id_token,
        scope: scope.to_string(),
    }))
}

/// The `error` code of a token-endpoint refusal (RFC 6749 §5.2), which also
/// fixes its status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[doc(hidden)]
pub enum TokenErrorCode {
    /// A required parameter is missing, or the body is not a form (400).
    InvalidRequest,
    /// The client is unknown, disabled, built in for another route, or
    /// presented the wrong secret (401).
    InvalidClient,
    /// The code or refresh token is invalid, expired, used, or bound to
    /// another client or redirect URI; the PKCE verifier does not match; or
    /// the grant's user is gone or disabled (400).
    InvalidGrant,
    /// The `grant_type` is neither `authorization_code` nor
    /// `refresh_token` (400).
    UnsupportedGrantType,
    /// A library read or write, or the token signing, failed (500). RFC
    /// 6749 defines this code for the authorization endpoint; token
    /// clients read it the same way.
    ServerError,
}

impl TokenErrorCode {
    /// The HTTP status RFC 6749 §5.2 answers this code with.
    ///
    /// # Returns
    ///
    /// 401 for `invalid_client`, 500 for `server_error`, else 400.
    fn status(self) -> StatusCode {
        match self {
            TokenErrorCode::InvalidClient => StatusCode::UNAUTHORIZED,
            TokenErrorCode::ServerError => StatusCode::INTERNAL_SERVER_ERROR,
            TokenErrorCode::InvalidRequest
            | TokenErrorCode::InvalidGrant
            | TokenErrorCode::UnsupportedGrantType => StatusCode::BAD_REQUEST,
        }
    }
}

/// A token-endpoint refusal as RFC 6749 §5.2 writes it: JSON with an
/// `error` code and a human-readable `error_description`, sent with
/// `Cache-Control: no-store`.
#[derive(Debug, Clone, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct TokenError {
    /// What went wrong, as a client library branches on it.
    error: TokenErrorCode,
    /// A sentence for the person debugging the client; never a secret or
    /// a token.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "The authorization code is invalid, expired or already used.")]
    error_description: Option<&'static str>,
}

impl TokenError {
    /// A refusal with `code` and `description`.
    ///
    /// # Arguments
    ///
    /// * `code` - The RFC 6749 error code, which picks the status.
    /// * `description` - The `error_description` sentence.
    ///
    /// # Returns
    ///
    /// The refusal.
    pub fn new(code: TokenErrorCode, description: &'static str) -> Self {
        Self {
            error: code,
            error_description: Some(description),
        }
    }

    /// The `invalid_request` refusal, for a missing parameter.
    ///
    /// # Arguments
    ///
    /// * `description` - The sentence naming the parameter.
    ///
    /// # Returns
    ///
    /// The refusal.
    pub fn invalid_request(description: &'static str) -> Self {
        Self::new(TokenErrorCode::InvalidRequest, description)
    }

    /// The `invalid_client` refusal, which says nothing about which check
    /// failed.
    ///
    /// # Returns
    ///
    /// The refusal.
    pub fn invalid_client() -> Self {
        Self::new(
            TokenErrorCode::InvalidClient,
            "The client could not be authenticated.",
        )
    }

    /// The `server_error` refusal for a failed library read or write.
    ///
    /// # Returns
    ///
    /// The refusal.
    pub fn server_error() -> Self {
        Self::new(
            TokenErrorCode::ServerError,
            "The token could not be issued. Try again.",
        )
    }
}

impl IntoResponse for TokenError {
    fn into_response(self) -> Response {
        (
            self.error.status(),
            [(header::CACHE_CONTROL, "no-store")],
            Json(self),
        )
            .into_response()
    }
}

/// Returns `sub` / `name` / `preferred_username` for a valid access JWT.
#[utoipa::path(
    get,
    path = "/oidc/userinfo",
    security(("oidcAccessToken" = [])),
    responses(
        (status = 200, description = "Claims for the token's user.", body = UserinfoResponse),
        (status = 401, description = "The access token is missing or invalid."),
        (status = 403, description = "The token's user is disabled."),
        (status = 500, description = "The user could not be read."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn userinfo(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<UserinfoResponse>, StatusCode> {
    let token = bearer_token(&headers).ok_or(StatusCode::UNAUTHORIZED)?;
    let hmac_key = signing_key(&state).await;
    let claims = verify_jwt(&hmac_key, token).ok_or(StatusCode::UNAUTHORIZED)?;
    if claims.get("token_use").and_then(|v| v.as_str()) != Some("access") {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let sub = claims
        .get("sub")
        .and_then(|v| v.as_str())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let user_id: i64 = sub.parse().map_err(|_| StatusCode::UNAUTHORIZED)?;
    let library = state.library_snapshot().await;
    let user = library
        .get_user(user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    if matches!(user.status, bookclerk_library::UserStatus::Disabled) {
        return Err(StatusCode::FORBIDDEN);
    }
    let scope = claims
        .get("scope")
        .and_then(|v| v.as_str())
        .unwrap_or("openid profile");
    Ok(Json(UserinfoResponse::for_user(
        sub.to_owned(),
        &user,
        scope,
    )))
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// Standard OIDC claims for `GET /oidc/userinfo`, limited to the token's scopes.
pub struct UserinfoResponse {
    /// Subject: the Bookclerk `users.id` as a string.
    #[schema(example = "7")]
    pub sub: String,
    /// Display name (`profile` scope), when the user has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "Sam")]
    pub name: Option<String>,
    /// Login name (`profile` scope), when the user has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "sam")]
    pub preferred_username: Option<String>,
    /// Email (`email` scope), when the user has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "sam@example.com")]
    pub email: Option<String>,
    /// Always `true` when `email` is present: Bookclerk trusts the address the Owner recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = true)]
    pub email_verified: Option<bool>,
}

impl UserinfoResponse {
    /// Builds the claims `scope` allows for `user`, the same set for the ID token and userinfo.
    ///
    /// `profile` adds the display and login names when the user has them;
    /// `email` adds a non-blank email with `email_verified: true`. Claims
    /// the user lacks are omitted rather than sent as `null`.
    pub fn for_user(sub: String, user: &bookclerk_library::UserRecord, scope: &str) -> Self {
        let mut body = Self {
            sub,
            name: None,
            preferred_username: None,
            email: None,
            email_verified: None,
        };
        if scope_has(scope, "profile") {
            body.name = user
                .display_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            body.preferred_username = user.login_name.clone();
        }
        if scope_has(scope, "email") {
            if let Some(email) = user
                .email
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                body.email = Some(email.to_owned());
                body.email_verified = Some(true);
            }
        }
        body
    }
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// Form body for `POST /oidc/revoke` (RFC 7009-style refresh-token revoke).
pub struct RevokeForm {
    /// Token to revoke; treated as a refresh token (hashed before lookup). Its whole grant ends.
    #[schema(example = "9a8b7c6d5e4f4a3b8c2d1e0f9a8b7c6d.1f2e3d4c5b6a49788695a4b3c2d1e0f9")]
    pub token: String,
    /// Optional hint ignored; this server only stores refresh tokens.
    #[schema(example = "refresh_token")]
    pub token_type_hint: Option<String>,
}

/// Best-effort refresh-token revoke; always returns 200 per RFC 7009. Any
/// token of a grant ends the grant.
#[utoipa::path(
    post,
    path = "/oidc/revoke",
    request_body(content = RevokeForm, content_type = "application/x-www-form-urlencoded"),
    responses(
        (status = 200, description = "Always 200 (RFC 7009)."),
    ),
)]
#[doc(hidden)]
pub async fn revoke(
    State(state): State<Arc<AppState>>,
    Form(form): Form<RevokeForm>,
) -> StatusCode {
    if let Some(token) = OidcRefreshToken::parse(&form.token) {
        let library = state.library_snapshot().await;
        let _ = library.revoke_oidc_refresh_grant(&token.grant_hash()).await;
    }
    let _ = form.token_type_hint;
    StatusCode::OK
}

/// Issuer origin from `integrations.public_origin`, else this request, else localhost.
#[doc(hidden)]
pub async fn issuer_base(state: &AppState, headers: Option<&HeaderMap>) -> String {
    let cfg = state.config.read().await;
    crate::origin::effective_origin_from_config(&cfg, headers)
}

/// Derives the HS256 key from the operator token (not the User session).
#[doc(hidden)]
pub async fn signing_key(state: &AppState) -> [u8; 32] {
    let auth = state.auth_snapshot().await;
    let mut hasher = Sha256::new();
    hasher.update(b"bookclerk-oidc-hs256-v1:");
    hasher.update(auth.token.as_bytes());
    hasher.finalize().into()
}

/// Encodes an HS256 JWT; fails with 500 if claims cannot be serialized.
///
/// # Errors
///
/// Returns the HTTP status the route answers with when the caller is not allowed, the request is malformed or the store fails.
#[doc(hidden)]
pub fn sign_jwt(key: &[u8; 32], claims: &serde_json::Value) -> Result<String, StatusCode> {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let payload = URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(claims).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?);
    let signing_input = format!("{header}.{payload}");
    let sig = URL_SAFE_NO_PAD.encode(hmac_sha256(key, signing_input.as_bytes()));
    Ok(format!("{signing_input}.{sig}"))
}

/// Verifies HS256 signature and `exp`; returns `None` on any failure.
#[doc(hidden)]
pub fn verify_jwt(key: &[u8; 32], token: &str) -> Option<serde_json::Value> {
    let mut parts = token.split('.');
    let header = parts.next()?;
    let payload = parts.next()?;
    let sig = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let signing_input = format!("{header}.{payload}");
    let expected = hmac_sha256(key, signing_input.as_bytes());
    let got = URL_SAFE_NO_PAD.decode(sig).ok()?;
    if !constant_time_eq(expected.as_slice(), got.as_slice()) {
        return None;
    }
    let json = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let claims: serde_json::Value = serde_json::from_slice(&json).ok()?;
    let now = Utc::now().timestamp();
    if let Some(exp) = claims.get("exp").and_then(|v| v.as_i64()) {
        if now >= exp {
            return None;
        }
    }
    Some(claims)
}

/// HMAC-SHA256 (RFC 2104) without pulling `hmac` (digest 0.10 vs sha2 0.11).
#[doc(hidden)]
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK: usize = 64;
    let mut key_block = [0u8; BLOCK];
    if key.len() > BLOCK {
        let hashed = Sha256::digest(key);
        key_block[..hashed.len()].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    outer.finalize().into()
}

/// Computes the RFC 7636 S256 challenge (base64url SHA-256 of the verifier).
#[doc(hidden)]
pub fn pkce_s256_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

/// Redirects the RP with `error` (and `state` when present).
///
/// # Errors
///
/// 400 when `redirect_uri` is not an absolute URL.
#[doc(hidden)]
pub fn redirect_error(
    redirect_uri: &str,
    state: Option<&str>,
    error: &str,
) -> Result<Response, StatusCode> {
    client_redirect(redirect_uri, state, ("error", error))
}

/// Extracts a non-empty Bearer token from `Authorization`, if present.
#[doc(hidden)]
pub fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    value
        .strip_prefix("Bearer ")
        .or_else(|| value.strip_prefix("bearer "))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// Reads a named cookie value from the request `Cookie` header.
#[doc(hidden)]
pub fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let cookie = headers.get(header::COOKIE)?.to_str().ok()?;
    for part in cookie.split(';') {
        let part = part.trim();
        if let Some(value) = part.strip_prefix(&format!("{name}=")) {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

/// Rebuilds the authorize query string so login can return the user here.
#[doc(hidden)]
pub fn serde_urlencoded_query(q: &AuthorizeQuery) -> Option<String> {
    let mut pairs = vec![
        ("client_id", q.client_id.as_str()),
        ("redirect_uri", q.redirect_uri.as_str()),
        ("response_type", q.response_type.as_str()),
        ("code_challenge", q.code_challenge.as_str()),
    ];
    if let Some(s) = q.scope.as_deref() {
        pairs.push(("scope", s));
    }
    if let Some(s) = q.state.as_deref() {
        pairs.push(("state", s));
    }
    if let Some(s) = q.code_challenge_method.as_deref() {
        pairs.push(("code_challenge_method", s));
    }
    Some(
        pairs
            .into_iter()
            .map(|(k, v)| format!("{}={}", urlencoding_encode(k), urlencoding_encode(v)))
            .collect::<Vec<_>>()
            .join("&"),
    )
}

/// Percent-encodes a string for query values (RFC 3986 unreserved left intact).
#[doc(hidden)]
pub fn urlencoding_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Durable OIDC ownership: PluginKey when present, otherwise the display alias.
fn durable_oidc_owner(plugin_key: &str, alias: &str) -> String {
    let key = plugin_key.trim();
    if key.is_empty() {
        alias.to_string()
    } else {
        key.to_string()
    }
}

/// One plugin-owned OIDC client to materialize (from `oidcClients` or plugin.toml).
#[derive(Debug, Clone)]
#[doc(hidden)]
pub struct PluginOidcSync {
    /// Provenance-qualified PluginKey that owns this client (alias only for test doubles).
    pub plugin_id: String,
    /// OAuth `client_id`.
    pub client_id: String,
    /// Operator-facing card title.
    pub display_name: String,
    /// Path appended to the plugin origin.
    pub callback_path: String,
    /// Dotted config key for the player origin.
    pub origin_config_key: String,
    /// Refresh-token default for **new** rows only.
    pub issue_refresh_token: bool,
    /// Scope default for **new** rows only.
    pub default_scopes: Vec<String>,
}

/// Materialize plugin-owned OIDC clients from guest RPC and `plugin.toml`.
///
/// Used at startup and after config reload. New plugin clients start disabled;
/// existing rows keep their enable flag while redirects refresh from plugin
/// settings.
///
/// # Errors
///
/// Returns the store error when reading or writing the library fails.
pub async fn sync_plugin_oidc_clients(state: &AppState) -> bookclerk_library::Result<()> {
    let templates = collect_plugin_oidc_templates(state).await;
    sync_plugin_oidc_clients_with(state, &templates).await
}

/// Collect templates from discovered `[[oidc.clients]]` and loaded `oidcClients` RPCs.
async fn collect_plugin_oidc_templates(state: &AppState) -> Vec<PluginOidcSync> {
    let mut by_key = std::collections::BTreeMap::<(String, String), PluginOidcSync>::new();
    let cfg = state.config.read().await.clone();
    let discovered = bookclerk_config::task::spawn_blocking(move || {
        bookclerk_plugin_host::discover_plugins(&cfg).unwrap_or_default()
    })
    .await
    .unwrap_or_default();
    for plugin in discovered {
        for client in &plugin.manifest.oidc.clients {
            let sync = PluginOidcSync {
                plugin_id: plugin.plugin_key().canonical().to_string(),
                client_id: client.client_id.clone(),
                display_name: if client.display_name.trim().is_empty() {
                    client.client_id.clone()
                } else {
                    client.display_name.clone()
                },
                callback_path: client.callback_path.clone(),
                origin_config_key: client.origin_config_key.clone(),
                issue_refresh_token: client.issue_refresh_token,
                default_scopes: if client.default_scopes.is_empty() {
                    vec!["openid".into(), "profile".into()]
                } else {
                    client.default_scopes.clone()
                },
            };
            by_key.insert((sync.plugin_id.clone(), sync.client_id.clone()), sync);
        }
    }
    for integration in state.integrations.read().await.all() {
        let Ok(clients) = integration.provided_oidc_clients().await else {
            continue;
        };
        for client in clients {
            let sync = PluginOidcSync {
                plugin_id: durable_oidc_owner(integration.plugin_key(), integration.id()),
                client_id: client.client_id.clone(),
                display_name: if client.display_name.trim().is_empty() {
                    client.client_id.clone()
                } else {
                    client.display_name
                },
                callback_path: client.callback_path,
                origin_config_key: client.origin_config_key,
                issue_refresh_token: client.issue_refresh_token,
                default_scopes: if client.default_scopes.is_empty() {
                    vec!["openid".into(), "profile".into()]
                } else {
                    client.default_scopes
                },
            };
            by_key.insert((sync.plugin_id.clone(), sync.client_id.clone()), sync);
        }
    }
    by_key.into_values().collect()
}

/// Upserts the given plugin templates (tests pass a fixed list).
///
/// A template that may not have its `client_id` is skipped with a warning and
/// does not stop the others: a built-in id, one that a custom client or
/// another plugin owns, or one that several plugins claim while none owns it.
/// A client whose plugin's settings cannot be read stays as it is.
///
/// # Errors
///
/// Returns the store error when reading or writing the library fails.
#[doc(hidden)]
pub async fn sync_plugin_oidc_clients_with(
    state: &AppState,
    templates: &[PluginOidcSync],
) -> bookclerk_library::Result<()> {
    let library = state.library_snapshot().await;
    for tmpl in templates {
        if is_built_in_client_id(&tmpl.client_id) {
            tracing::warn!(
                plugin = %tmpl.plugin_id,
                "skipping a plugin OIDC client that claims a built-in client id"
            );
            continue;
        }
        let contested = templates
            .iter()
            .any(|other| other.client_id == tmpl.client_id && other.plugin_id != tmpl.plugin_id);
        if contested && library.get_oidc_client(&tmpl.client_id).await?.is_none() {
            tracing::warn!(
                plugin = %tmpl.plugin_id,
                client_id = %tmpl.client_id,
                "skipping a plugin OIDC client whose client id several plugins claim"
            );
            continue;
        }
        let base_url = match origin_from_instance_document(&library, tmpl).await {
            Ok(base_url) => base_url,
            Err(error) => {
                tracing::warn!(
                    plugin = %tmpl.plugin_id,
                    client_id = %tmpl.client_id,
                    %error,
                    "keeping a plugin OIDC client as it is: its plugin's settings did not load"
                );
                continue;
            }
        };
        let redirects = redirect_uris_from_plugin_base(&base_url, &tmpl.callback_path);
        let upserted = library
            .upsert_plugin_oidc_client(
                &tmpl.client_id,
                &tmpl.plugin_id,
                &tmpl.display_name,
                &tmpl.origin_config_key,
                &redirects,
                tmpl.issue_refresh_token,
                &tmpl.default_scopes,
            )
            .await;
        match upserted {
            Ok(_) => {}
            Err(bookclerk_library::LibraryError::Conflict(reason)) => {
                tracing::warn!(%reason, "skipping a plugin OIDC client");
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Splits a dotted `integrations.<alias>.<field>` origin key into its parts.
///
/// The field names a `[[settings]]` entry of the plugin's instance document;
/// `base_url` is the default field.
fn integration_origin_field(key: &str) -> Option<(&str, &str)> {
    let rest = key.strip_prefix("integrations.")?;
    let (alias, field) = rest.split_once('.').unwrap_or((rest, "base_url"));
    (!alias.is_empty() && !field.is_empty()).then_some((alias, field))
}

/// Reads a template's origin from its own plugin's default instance document.
///
/// # Returns
///
/// The operator's setting, or an empty string when the key is malformed or
/// names another plugin, the plugin is not enrolled, or the document does not
/// set the field. An alias is not unique, so the key alone does not say whose
/// settings it means.
///
/// # Errors
///
/// Returns the store error when a read fails, so that a database error is not
/// taken for a cleared setting.
async fn origin_from_instance_document(
    library: &bookclerk_library::LibraryStore,
    template: &PluginOidcSync,
) -> bookclerk_library::Result<String> {
    use bookclerk_control_plane::{
        default_instance_for_key, list_plugin_schemas, load_instance_config, SettingValue,
    };
    let Some((alias, field)) = integration_origin_field(&template.origin_config_key) else {
        return Ok(String::new());
    };
    let schemas = list_plugin_schemas(library).await?;
    let own = schemas.iter().any(|schema| {
        schema.plugin_key == template.plugin_id && schema.manifest_id.eq_ignore_ascii_case(alias)
    });
    if !own {
        return Ok(String::new());
    }
    let Some(instance) = default_instance_for_key(library, &template.plugin_id).await? else {
        return Ok(String::new());
    };
    let document = load_instance_config(library, &instance.id).await?;
    Ok(match document.body.settings.get(field) {
        Some(SettingValue::String(text)) => text.trim().to_string(),
        _ => String::new(),
    })
}

/// Build `{origin}{callback_path}` from an operator-set plugin server URL.
///
/// Loopback hosts also register the usual `localhost` / `127.0.0.1` alias.
#[must_use]
pub fn redirect_uris_from_plugin_base(base_url: &str, callback_path: &str) -> Vec<String> {
    let Some(origin) = normalize_plugin_origin(base_url) else {
        return Vec::new();
    };
    let path = if callback_path.starts_with('/') {
        callback_path.to_string()
    } else {
        format!("/{callback_path}")
    };
    let primary = format!("{origin}{path}");
    loopback_redirect_aliases(&primary)
}

/// Strip a trailing slash and keep only an http(s) origin from a plugin `base_url`.
fn normalize_plugin_origin(base_url: &str) -> Option<String> {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let url = Url::parse(trimmed).ok()?;
    if url.scheme() != "http" && url.scheme() != "https" {
        return None;
    }
    let host = url.host_str()?;
    match url.port() {
        Some(port) => Some(format!("{}://{host}:{port}", url.scheme())),
        None => Some(format!("{}://{host}", url.scheme())),
    }
}

/// Duplicate a loopback callback URI with `localhost` / `127.0.0.1` swapped.
fn loopback_redirect_aliases(uri: &str) -> Vec<String> {
    let Ok(mut url) = Url::parse(uri) else {
        return vec![uri.to_string()];
    };
    let host = url.host_str().unwrap_or("").to_string();
    let alt = match host.as_str() {
        "127.0.0.1" => Some("localhost"),
        "localhost" => Some("127.0.0.1"),
        "::1" => Some("localhost"),
        _ => None,
    };
    let mut out = vec![uri.to_string()];
    if let Some(alt_host) = alt {
        if url.set_host(Some(alt_host)).is_ok() {
            // The path as declared, so both URIs differ in the host alone.
            let path = uri.splitn(4, '/').nth(3).unwrap_or_default();
            let alias = format!("{}/{path}", &url[..Position::BeforePath]);
            if !out.iter().any(|u| u == &alias) {
                out.push(alias);
            }
        }
    }
    out
}

/// True when `name` appears as a space-delimited scope token.
#[doc(hidden)]
pub fn scope_has(scope: &str, name: &str) -> bool {
    scope
        .split_whitespace()
        .any(|s| s.eq_ignore_ascii_case(name))
}

/// Intersect requested scopes with the client's allowlist; always keep `openid` when allowed.
#[doc(hidden)]
pub fn intersect_scopes(requested: &str, allowed: &[String]) -> String {
    let requested: Vec<&str> = requested
        .split_whitespace()
        .filter(|s| !s.is_empty())
        .collect();
    let wanted = if requested.is_empty() {
        vec!["openid", "profile"]
    } else {
        requested
    };
    let mut out: Vec<String> = Vec::new();
    for scope in wanted {
        if allowed.iter().any(|a| a.eq_ignore_ascii_case(scope))
            && !out.iter().any(|s| s.eq_ignore_ascii_case(scope))
        {
            out.push(scope.to_string());
        }
    }
    if !out.iter().any(|s| s.eq_ignore_ascii_case("openid"))
        && allowed.iter().any(|a| a.eq_ignore_ascii_case("openid"))
    {
        out.insert(0, "openid".into());
    }
    if out.is_empty() {
        String::from("openid")
    } else {
        out.join(" ")
    }
}

/// JSON error body for OIDC client admin APIs (`error` is always `oidc_client`).
#[doc(hidden)]
pub fn oidc_client_error(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        Json(crate::http_error::ErrorJson::new(
            status,
            "oidc_client",
            message.into(),
        )),
    )
        .into_response()
}

/// True for the ids of the built-in public clients (a joining branch, a
/// clerk's library card and a player app's card), which are never stored
/// as registered clients.
fn is_built_in_client_id(id: &str) -> bool {
    let id = id.trim();
    id == bookclerk_node_proto::BRANCH_CLIENT_ID
        || id == bookclerk_node_proto::CLERK_CLIENT_ID
        || id == bookclerk_player_api::oauth::PLAYER_CLIENT_ID
}

/// Reject empty, oversized, or punctuation-heavy client ids.
///
/// # Errors
///
/// Returns a message saying why the step failed.
#[doc(hidden)]
pub fn validate_client_id(id: &str) -> Result<(), String> {
    let trimmed = id.trim();
    if is_built_in_client_id(trimmed) {
        return Err(format!("client id {trimmed} is built in"));
    }
    if trimmed.len() < 2 || trimmed.len() > 128 {
        return Err("client id must be 2–128 characters".into());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~'))
    {
        return Err("client id may only contain letters, digits, '.', '_', '-', and '~'".into());
    }
    Ok(())
}

/// Parse redirect URIs, skipping blanks; require at least one http(s) URL.
///
/// # Errors
///
/// Returns a message saying why the step failed.
#[doc(hidden)]
pub fn validate_redirect_uris(uris: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for raw in uris {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed = url::Url::parse(trimmed)
            .map_err(|_| format!("redirect URI is not an absolute URL: {trimmed}"))?;
        if parsed.scheme() != "http" && parsed.scheme() != "https" {
            return Err("redirect URIs must use http or https".into());
        }
        if parsed.cannot_be_a_base() {
            return Err("redirect URIs must be absolute".into());
        }
        out.push(trimmed.to_string());
    }
    if out.is_empty() {
        return Err("at least one redirect URI is required".into());
    }
    Ok(out)
}

/// Keep `openid` plus optional `profile` / `email` in a stable order.
#[doc(hidden)]
pub fn normalize_client_scopes(scopes: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for wanted in ["openid", "profile", "email"] {
        if scopes.iter().any(|s| s.trim().eq_ignore_ascii_case(wanted)) {
            out.push(wanted.to_string());
        }
    }
    if !out.iter().any(|s| s == "openid") {
        out.insert(0, "openid".into());
    }
    out
}

/// Random URL-safe secret shown once on create or rotate.
#[doc(hidden)]
pub fn generate_client_secret() -> String {
    let mut buf = [0u8; 32];
    rand::rng().fill_bytes(&mut buf);
    URL_SAFE_NO_PAD.encode(buf)
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// A Bookclerk-as-IdP client as operators see it; the secret appears only when freshly minted.
pub struct OidcClientView {
    /// Public client id used at the authorize and token endpoints.
    #[schema(example = "audiobookshelf")]
    pub client_id: String,
    /// Operator-facing display name.
    #[schema(example = "Audiobookshelf")]
    pub name: Option<String>,
    /// Allowed OAuth redirect URIs.
    #[schema(example = json!(["https://abs.example.com/auth/openid/callback"]))]
    pub redirect_uris: Vec<String>,
    /// Whether the client authenticates with a secret (otherwise it is a public PKCE client).
    #[schema(example = true)]
    pub confidential: bool,
    /// Whether token responses include a refresh token.
    #[schema(example = true)]
    pub issue_refresh_token: bool,
    /// Scopes the client may be granted.
    #[schema(example = json!(["openid", "profile", "email"]))]
    pub allowed_scopes: Vec<String>,
    /// Same as `confidential`: a secret hash is stored.
    #[schema(example = true)]
    pub has_secret: bool,
    /// Whether the authorize and token endpoints accept this client.
    #[schema(example = true)]
    pub enabled: bool,
    /// Plugin that provides this client, or `null` for an operator-created one.
    #[schema(example = "audiobookshelf")]
    pub plugin_id: Option<String>,
    /// The new secret, shown once after create, rotate-secret, or a PUT that makes a public client confidential; never stored in clear.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "K3mP9qT2vX8bN5cR7wZ1yA4dF6hJ0lS2uE9gI3oV5kM")]
    pub client_secret: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body for `GET /api/auth/oidc/clients`.
pub struct OidcClientsResponse {
    /// Every registered client, without secrets.
    pub clients: Vec<OidcClientView>,
}

/// Operator JSON for a client; `secret` is included only when freshly minted.
#[doc(hidden)]
pub fn client_view(
    client: &bookclerk_library::OidcClientRecord,
    secret: Option<String>,
) -> OidcClientView {
    OidcClientView {
        client_id: client.client_id.clone(),
        name: client.name.clone(),
        redirect_uris: client.redirect_uris.clone(),
        confidential: client.has_secret(),
        issue_refresh_token: client.issue_refresh_token,
        allowed_scopes: client.allowed_scopes.clone(),
        has_secret: client.has_secret(),
        enabled: client.enabled,
        plugin_id: client.plugin_id.clone(),
        client_secret: secret,
    }
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// Body for creating or updating a Bookclerk-as-IdP client.
#[doc(hidden)]
pub struct OidcClientWrite {
    /// Public client_id (create only; path wins on update).
    #[serde(default)]
    #[schema(example = "audiobookshelf")]
    pub client_id: Option<String>,
    /// Operator-facing display name.
    #[serde(default)]
    #[schema(example = "Audiobookshelf")]
    pub name: Option<String>,
    /// Allowed OAuth redirect URIs.
    #[serde(default)]
    #[schema(example = json!(["https://abs.example.com/auth/openid/callback"]))]
    pub redirect_uris: Vec<String>,
    /// When true, mint a client secret (confidential). When false, public PKCE.
    #[serde(default)]
    #[schema(example = true)]
    pub confidential: bool,
    /// When true, token responses include a refresh token.
    #[serde(default = "default_true")]
    #[schema(example = true)]
    pub issue_refresh_token: bool,
    /// Scopes this client may request (`openid`, `profile`, `email`).
    #[serde(default)]
    #[schema(example = json!(["openid", "profile", "email"]))]
    pub allowed_scopes: Vec<String>,
    /// When true, authorize and token endpoints accept this client.
    #[serde(default = "default_true")]
    #[schema(example = true)]
    pub enabled: bool,
}

/// Serde default for `issue_refresh_token` (on unless the operator opts out).
fn default_true() -> bool {
    true
}

/// Owner/operator list of Bookclerk-as-IdP clients (secrets never included).
#[utoipa::path(
    get,
    path = "/api/auth/oidc/clients",
    responses(
        (status = 200, description = "Registered clients (no secrets).", body = OidcClientsResponse, example = json!({"clients": [{"client_id": "audiobookshelf", "name": "Audiobookshelf", "redirect_uris": ["https://abs.example.com/auth/openid/callback"], "confidential": true, "issue_refresh_token": true, "allowed_scopes": ["openid", "profile", "email"], "has_secret": true, "enabled": true, "plugin_id": "audiobookshelf"}]})),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller is neither the operator nor an Owner (`forbidden`), or must enroll a second factor first (`mfa_enrollment_required`).", body = crate::http_error::ErrorJson, examples(
            ("forbidden" = (summary = "The caller is neither the operator nor an Owner.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
            ("mfa_enrollment_required" = (summary = "The Owner must enroll a second factor first.", value = json!({"error": "mfa_enrollment_required", "message": "This server requires a passkey or authenticator app. Set one up to continue, or log out and finish later.", "status": 403}))),
        )),
        (status = 500, description = "The clients could not be read (`oidc_client`).", body = crate::http_error::ErrorJson, example = json!({"error": "oidc_client", "message": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection", "status": 500})),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn list_clients(
    State(state): State<Arc<AppState>>,
) -> Result<Json<OidcClientsResponse>, Response> {
    let library = state.library_snapshot().await;
    let clients = library
        .list_oidc_clients()
        .await
        .map_err(|err| oidc_client_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    Ok(Json(OidcClientsResponse {
        clients: clients.iter().map(|c| client_view(c, None)).collect(),
    }))
}

/// Create a client; confidential clients return the generated secret once.
#[utoipa::path(
    post,
    path = "/api/auth/oidc/clients",
    request_body = OidcClientWrite,
    responses(
        (status = 200, description = "The client; a confidential client's secret appears once.", body = OidcClientView),
        (status = 400, description = "The client id or a redirect URI is invalid (`oidc_client`).", body = crate::http_error::ErrorJson, example = json!({"error": "oidc_client", "message": "at least one redirect URI is required", "status": 400})),
        (status = 409, description = "A client with this id already exists (`oidc_client`).", body = crate::http_error::ErrorJson, example = json!({"error": "oidc_client", "message": "a client with this id already exists", "status": 409})),
        (status = 500, description = "The client could not be read or stored (`oidc_client`).", body = crate::http_error::ErrorJson, example = json!({"error": "oidc_client", "message": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection", "status": 500})),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn create_client(
    State(state): State<Arc<AppState>>,
    Json(body): Json<OidcClientWrite>,
) -> Result<Json<OidcClientView>, Response> {
    let client_id = body.client_id.unwrap_or_default();
    validate_client_id(&client_id)
        .map_err(|msg| oidc_client_error(StatusCode::BAD_REQUEST, msg))?;
    let redirects = validate_redirect_uris(&body.redirect_uris)
        .map_err(|msg| oidc_client_error(StatusCode::BAD_REQUEST, msg))?;
    let scopes = normalize_client_scopes(&body.allowed_scopes);
    let secret = if body.confidential {
        Some(generate_client_secret())
    } else {
        None
    };
    let hash = secret.as_deref().map(hash_token);
    let library = state.library_snapshot().await;
    if library
        .get_oidc_client(client_id.trim())
        .await
        .map_err(|err| oidc_client_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?
        .is_some()
    {
        return Err(oidc_client_error(
            StatusCode::CONFLICT,
            "a client with this id already exists",
        ));
    }
    let client = library
        .insert_oidc_client(
            client_id.trim(),
            hash.as_deref(),
            &redirects,
            body.name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            body.issue_refresh_token,
            &scopes,
            body.enabled,
            None,
        )
        .await
        .map_err(|err| oidc_client_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    Ok(Json(client_view(&client, secret)))
}

/// Update redirects, name, scopes, and public/confidential mode; switching a public client to confidential mints its secret, shown once.
#[utoipa::path(
    put,
    path = "/api/auth/oidc/clients/{client_id}",
    params(("client_id" = String, Path, description = "Client id.")),
    request_body = OidcClientWrite,
    responses(
        (status = 200, description = "The client after the change; when the update made a public client confidential, its new secret appears once.", body = OidcClientView),
        (status = 400, description = "The client id or a redirect URI is invalid (`oidc_client`).", body = crate::http_error::ErrorJson, example = json!({"error": "oidc_client", "message": "client id may only contain letters, digits, '.', '_', '-', and '~'", "status": 400})),
        (status = 404, description = "No such client (`oidc_client`).", body = crate::http_error::ErrorJson, example = json!({"error": "oidc_client", "message": "unknown client", "status": 404})),
        (status = 500, description = "The client could not be read or stored (`oidc_client`).", body = crate::http_error::ErrorJson, example = json!({"error": "oidc_client", "message": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection", "status": 500})),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn update_client(
    State(state): State<Arc<AppState>>,
    Path(client_id): Path<String>,
    Json(body): Json<OidcClientWrite>,
) -> Result<Json<OidcClientView>, Response> {
    validate_client_id(&client_id)
        .map_err(|msg| oidc_client_error(StatusCode::BAD_REQUEST, msg))?;
    let scopes = normalize_client_scopes(&body.allowed_scopes);
    let library = state.library_snapshot().await;
    let existing = library
        .get_oidc_client(&client_id)
        .await
        .map_err(|err| oidc_client_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?
        .ok_or_else(|| oidc_client_error(StatusCode::NOT_FOUND, "unknown client"))?;
    let redirects = if existing.is_plugin_provided() {
        existing.redirect_uris.clone()
    } else {
        validate_redirect_uris(&body.redirect_uris)
            .map_err(|msg| oidc_client_error(StatusCode::BAD_REQUEST, msg))?
    };
    let (secret_action, generated_secret) = if body.confidential && !existing.has_secret() {
        let raw = generate_client_secret();
        (Some(Some(hash_token(&raw))), Some(raw))
    } else if !body.confidential && existing.has_secret() {
        (Some(None), None)
    } else {
        (None, None)
    };
    let updated = library
        .update_oidc_client(
            &client_id,
            &redirects,
            body.name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty()),
            body.issue_refresh_token,
            &scopes,
            body.enabled,
            secret_action,
        )
        .await
        .map_err(|err| oidc_client_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?
        .ok_or_else(|| oidc_client_error(StatusCode::NOT_FOUND, "unknown client"))?;
    Ok(Json(client_view(&updated, generated_secret)))
}

/// Delete a registered client.
#[utoipa::path(
    delete,
    path = "/api/auth/oidc/clients/{client_id}",
    params(("client_id" = String, Path, description = "Client id.")),
    responses(
        (status = 204, description = "The client was deleted."),
        (status = 404, description = "No such client (`oidc_client`).", body = crate::http_error::ErrorJson, example = json!({"error": "oidc_client", "message": "unknown client", "status": 404})),
        (status = 409, description = "The client is provided by a plugin; disable it instead (`oidc_client`).", body = crate::http_error::ErrorJson, example = json!({"error": "oidc_client", "message": "plugin-provided clients cannot be deleted; disable them instead", "status": 409})),
        (status = 500, description = "The client could not be read or removed (`oidc_client`).", body = crate::http_error::ErrorJson, example = json!({"error": "oidc_client", "message": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection", "status": 500})),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn delete_client(
    State(state): State<Arc<AppState>>,
    Path(client_id): Path<String>,
) -> Result<StatusCode, Response> {
    let library = state.library_snapshot().await;
    let existing = library
        .get_oidc_client(&client_id)
        .await
        .map_err(|err| oidc_client_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    if existing
        .as_ref()
        .is_some_and(bookclerk_library::OidcClientRecord::is_plugin_provided)
    {
        return Err(oidc_client_error(
            StatusCode::CONFLICT,
            "plugin-provided clients cannot be deleted; disable them instead",
        ));
    }
    let deleted = library
        .delete_oidc_client(&client_id)
        .await
        .map_err(|err| oidc_client_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;
    if deleted {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(oidc_client_error(StatusCode::NOT_FOUND, "unknown client"))
    }
}

/// Mint a new secret for a confidential client; plaintext is returned once.
#[utoipa::path(
    post,
    path = "/api/auth/oidc/clients/{client_id}/rotate-secret",
    params(("client_id" = String, Path, description = "Client id.")),
    responses(
        (status = 200, description = "The client with its new secret (shown once).", body = OidcClientView),
        (status = 404, description = "No such client (`oidc_client`).", body = crate::http_error::ErrorJson, example = json!({"error": "oidc_client", "message": "unknown client", "status": 404})),
        (status = 500, description = "The secret could not be stored (`oidc_client`).", body = crate::http_error::ErrorJson, example = json!({"error": "oidc_client", "message": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection", "status": 500})),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn rotate_client_secret(
    State(state): State<Arc<AppState>>,
    Path(client_id): Path<String>,
) -> Result<Json<OidcClientView>, Response> {
    let raw = generate_client_secret();
    let library = state.library_snapshot().await;
    let updated = library
        .set_oidc_client_secret(&client_id, Some(&hash_token(&raw)))
        .await
        .map_err(|err| oidc_client_error(StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?
        .ok_or_else(|| oidc_client_error(StatusCode::NOT_FOUND, "unknown client"))?;
    Ok(Json(client_view(&updated, Some(raw))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_s256_matches_known_vector() {
        // RFC 7636 appendix B
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = pkce_s256_challenge(verifier);
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn jwt_round_trip() {
        let key = [7u8; 32];
        let token = sign_jwt(
            &key,
            &serde_json::json!({"sub":"1","exp": Utc::now().timestamp() + 60, "token_use":"access"}),
        )
        .unwrap();
        let claims = verify_jwt(&key, &token).unwrap();
        assert_eq!(claims["sub"], "1");
    }

    #[test]
    fn integration_origin_field_parses_alias_and_field() {
        assert_eq!(
            integration_origin_field("integrations.audiobookshelf.base_url"),
            Some(("audiobookshelf", "base_url"))
        );
        assert_eq!(
            integration_origin_field("integrations.audiobookshelf"),
            Some(("audiobookshelf", "base_url"))
        );
        assert_eq!(integration_origin_field("daemon.listen"), None);
        assert_eq!(integration_origin_field("integrations."), None);
    }

    #[test]
    fn plugin_redirects_from_base_url() {
        assert!(redirect_uris_from_plugin_base("", "/auth/openid/callback").is_empty());
        assert_eq!(
            redirect_uris_from_plugin_base("https://abs.example:13378/", "/auth/openid/callback"),
            vec![String::from(
                "https://abs.example:13378/auth/openid/callback"
            )]
        );
        let loopback =
            redirect_uris_from_plugin_base("http://127.0.0.1:13378", "/auth/openid/callback");
        assert_eq!(
            loopback,
            vec![
                String::from("http://127.0.0.1:13378/auth/openid/callback"),
                String::from("http://localhost:13378/auth/openid/callback"),
            ]
        );
    }

    #[test]
    fn a_loopback_alias_keeps_the_declared_path() {
        assert_eq!(
            redirect_uris_from_plugin_base("http://127.0.0.1:9000", "/cb/"),
            vec![
                String::from("http://127.0.0.1:9000/cb/"),
                String::from("http://localhost:9000/cb/"),
            ]
        );
    }

    #[test]
    fn oidc_owner_prefers_plugin_key() {
        assert_eq!(
            durable_oidc_owner("path:file:///tmp/abs#audiobookshelf", "audiobookshelf"),
            "path:file:///tmp/abs#audiobookshelf"
        );
        assert_eq!(durable_oidc_owner("", "audiobookshelf"), "audiobookshelf");
    }
}
