//! Operator and portal session authentication for the daemon HTTP API.

use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::connect_info::ConnectInfo;
use axum::extract::{FromRequestParts, Query, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Json};
use bookclerk_config::{register_temporary_secret, session_cookie_flags};
use bookclerk_control_plane::{storage_reach, AdminControl, StorageReach};
use bookclerk_integrations::{session_for_identity, session_for_identity_until};
use bookclerk_library::{
    check_password, classify_session_client, hash_new_password, hash_token, user_prefs_key,
    LibraryError, LibraryStore, SessionClientInfo, UserRole, UserStatus, OPERATOR_PREFS_KEY,
};
use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;
use uuid::Uuid;

use crate::api::{AppState, TrayHandoffHolder, TrayHandoffTicket};

use bookclerkd_core::account_throttle::{
    AccountAttempt, AccountRefusal, SignInAccount, SignInStep,
};
pub use bookclerkd_core::auth::*;
use bookclerkd_core::embedded::WindowRequest;
use bookclerkd_core::node_transport::LocalAddr;
use bookclerkd_core::origin::sign_in_origin;

/// Elevated Administrator→Operator session lifetime.
pub const ELEVATION_TTL: Duration = Duration::from_secs(15 * 60);

/// The client a request counts for in the sign-in throttle: its IPv4
/// address, its IPv6 `/64` network, or `"unknown"` without `ConnectInfo`.
#[doc(hidden)]
pub struct ClientIp(pub String);

impl ClientIp {
    /// The client behind `parts`, honoring `daemon.trusted_proxies`.
    pub async fn of(parts: &Parts, state: &AppState) -> Self {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip());
        let trusted = state.config.read().await.daemon.trusted_proxies.clone();
        Self(resolve_client_ip_key(peer, &parts.headers, &trusted))
    }
}

impl FromRequestParts<Arc<AppState>> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        Ok(Self::of(parts, state).await)
    }
}

/// Resolve the throttle/key client identity, honoring trusted reverse proxies.
fn resolve_client_ip_key(
    peer: Option<IpAddr>,
    headers: &HeaderMap,
    trusted_proxies: &[String],
) -> String {
    let Some(peer) = peer else {
        return String::from("unknown");
    };
    if peer_is_trusted(peer, trusted_proxies) {
        let forwarded = forwarded_client_ip(headers, trusted_proxies)
            .and_then(|client| client.parse::<IpAddr>().ok());
        if let Some(client) = forwarded {
            return client_network(client);
        }
    }
    client_network(peer)
}

/// The throttle key of a client address.
///
/// A provider gives one customer at least an IPv6 `/64`, whose hosts can use
/// any of its 2^64 addresses, so the whole network is one client. An IPv4
/// client of a dual-stack socket (`::ffff:a.b.c.d`) is keyed as IPv4, and
/// loopback as itself.
fn client_network(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V6(v6) if !v6.is_loopback() => {
            let network = u128::from(v6) & !u128::from(u64::MAX);
            format!("{}/64", std::net::Ipv6Addr::from(network))
        }
        ip @ (IpAddr::V4(_) | IpAddr::V6(_)) => ip.to_string(),
    }
}

/// True when this request is a direct loopback client (not a same-host reverse proxy).
///
/// `daemon.trusted_proxies` is ignored: those entries exist for login throttling,
/// not to bless operator tray handoff.
#[doc(hidden)]
pub fn is_direct_loopback_handoff(addr: SocketAddr, headers: &HeaderMap) -> bool {
    bookclerk_library::local_access::is_direct_loopback(
        addr,
        headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_bytes())),
    )
}

/// Refuse tray handoff that is not a direct loopback browser/tray call.
fn refuse_non_direct_loopback(addr: SocketAddr, headers: &HeaderMap) -> Result<(), StatusCode> {
    if is_direct_loopback_handoff(addr, headers) {
        return Ok(());
    }
    tracing::warn!(%addr, "tray handoff refused from non-direct loopback peer");
    Err(StatusCode::FORBIDDEN)
}

/// Client IP a chain of trusted reverse proxies reports, read from
/// `X-Forwarded-For` (preferred) or RFC 7239 `Forwarded`.
///
/// Each proxy appends the address it received the request from, so only the
/// right-hand end of the chain was written by proxies the operator trusts;
/// anything to the left of that came from the client and may be forged. The
/// hops are therefore read from right to left, skipping every hop that is
/// itself a trusted proxy, and the first hop that is not is the client.
///
/// # Arguments
///
/// * `headers` - request headers; every `X-Forwarded-For` (or `Forwarded`)
///   line counts, in order, as one chain.
/// * `trusted_proxies` - `daemon.trusted_proxies` entries (addresses or CIDRs).
///
/// # Returns
///
/// The client address, the leftmost hop when every hop is a trusted proxy, or
/// `None` when the header is absent, not text, or a hop that would have to be
/// read is not an IP address (the caller then keys on the peer).
fn forwarded_client_ip(headers: &HeaderMap, trusted_proxies: &[String]) -> Option<String> {
    let xff: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .map(|v| v.to_str())
        .collect::<Result<_, _>>()
        .ok()?;
    if !xff.is_empty() {
        return client_from_hops(
            xff.iter().flat_map(|line| line.split(',')).map(str::trim),
            trusted_proxies,
        );
    }
    let fwd: Vec<&str> = headers
        .get_all(header::FORWARDED)
        .iter()
        .map(|v| v.to_str())
        .collect::<Result<_, _>>()
        .ok()?;
    if fwd.is_empty() {
        return None;
    }
    let hops: Vec<&str> = fwd
        .iter()
        .flat_map(|line| line.split(','))
        .map(forwarded_element_for)
        .collect::<Option<_>>()?;
    client_from_hops(hops.into_iter(), trusted_proxies)
}

/// The node of one RFC 7239 `Forwarded` element's `for=` parameter, with any
/// quotes, IPv6 brackets and port removed; `None` when the element has none.
fn forwarded_element_for(element: &str) -> Option<&str> {
    element.split(';').find_map(|pair| {
        let (name, value) = pair.split_once('=')?;
        if !name.trim().eq_ignore_ascii_case("for") {
            return None;
        }
        let value = value.trim().trim_matches('"');
        if let Some(rest) = value.strip_prefix('[') {
            return rest.split_once(']').map(|(inside, _)| inside);
        }
        // An IPv4 node may carry `:port`; a bare IPv6 node is not allowed
        // unbracketed, so a value with more than one `:` is left whole and
        // fails to parse as an address.
        match value.split_once(':') {
            Some((host, port)) if !port.contains(':') => Some(host),
            _ => Some(value),
        }
    })
}

/// Walk proxy hops (leftmost first) from the right and return the first
/// address that is not a trusted proxy.
///
/// # Arguments
///
/// * `hops` - one entry per hop, leftmost (claimed client) first.
/// * `trusted_proxies` - `daemon.trusted_proxies` entries.
///
/// # Returns
///
/// The rightmost untrusted address; the leftmost address when every hop is
/// trusted; `None` when there are no hops or a hop reached before an
/// untrusted address is not an IP address.
fn client_from_hops<'a>(
    hops: impl DoubleEndedIterator<Item = &'a str>,
    trusted_proxies: &[String],
) -> Option<String> {
    let mut leftmost = None;
    for hop in hops.rev() {
        let ip = hop.trim().parse::<IpAddr>().ok()?;
        if !peer_is_trusted(ip, trusted_proxies) {
            return Some(ip.to_string());
        }
        leftmost = Some(ip);
    }
    leftmost.map(|ip| ip.to_string())
}

/// How long a previous operator token remains valid after rotate/reload.
pub const OPERATOR_TOKEN_GRACE: Duration = Duration::from_secs(60);

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// JSON body for `POST /api/auth/login` (operator token).
pub struct LoginRequest {
    /// Operator token from the client; compared in constant time and never persisted.
    #[schema(example = "9b1e4f6a2c8d3e5f7a0b1c2d3e4f5a6b7c8d9e0f1a2b3c4d5e6f7a8b9c0d1e2f")]
    pub token: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body for `GET /api/auth/me`.
pub struct AuthMeResponse {
    /// Whether the request resolved to an operator, portal, or impersonated session.
    #[schema(example = true)]
    pub authenticated: bool,
    /// `operator`, `owner`, `administrator`, or `member` (legacy clients may
    /// still send `portal`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "administrator")]
    pub role: Option<String>,
    /// Configured post-auth landing view (`discover` / `library` / `accounts` /
    /// `wishlist`).
    /// Loaded from per-user DB preferences (not config.toml).
    #[schema(example = "library")]
    pub default_view: String,
    /// Whether this session may acquire / scan / manage jobs.
    /// True for operator and administrator.
    #[schema(example = true)]
    pub can_acquire: bool,
    /// True when this operator session was created via Owner elevate.
    #[schema(example = false)]
    pub elevated: bool,
    /// Whether this session reaches the node administration routes and the
    /// library Status page: the operator, an Owner or Administrator, or a
    /// Member who owns at least one node (a branch they linked).
    #[schema(example = false)]
    pub administers_nodes: bool,
    /// Present when the operator is impersonating a User.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub impersonating: Option<AuthMeImpersonating>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Linked portal identity when the caller is a portal (or impersonated) user.
    pub portal: Option<PortalMeInfo>,
    /// First-party user when the session is linked to a `users` row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<AuthMeUser>,
    /// Password-login second-factor policy and this user's enrollment.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub second_factor: Option<AuthSecondFactor>,
    /// Whether the caller's "See prices and store links" member control
    /// allows prices and store links. The library already drops them from
    /// its answers when it does not; the app uses this to show no store
    /// links of its own either. Always true for the operator.
    #[schema(example = true)]
    pub see_prices: bool,
    /// Whether the library has a storage destination to acquire books to, on
    /// any node. False says no book can be acquired here by anybody, so the
    /// app offers it to nobody; `can_acquire` says whether this caller may.
    #[schema(example = true)]
    pub acquires_books: bool,
    /// Whether this node has a storage destination, so it can hold books to
    /// play. False says nothing plays from here, in the app or in a player
    /// app.
    #[schema(example = true)]
    pub plays_books: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// Host MFA policy plus whether this user has TOTP and/or passkeys.
pub struct AuthSecondFactor {
    /// `daemon.auth.require_second_factor`.
    #[schema(example = false)]
    pub required: bool,
    /// Confirmed authenticator-app TOTP.
    #[schema(example = true)]
    pub totp: bool,
    /// Number of registered passkeys.
    #[schema(example = 1)]
    pub passkey_count: u64,
    /// True when TOTP is enabled or at least one passkey exists.
    #[schema(example = true)]
    pub enrolled: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// Target user shown while an operator session is impersonating.
pub struct AuthMeImpersonating {
    /// First-party `users.id` being impersonated.
    #[schema(example = 7)]
    pub user_id: i64,
    /// Display name of the impersonated user when the row exists.
    #[schema(example = "Sam")]
    pub display_name: Option<String>,
    /// Seconds until the operator session behind the impersonation ends, and
    /// the impersonation with it. The browser is then signed out.
    #[schema(example = 840)]
    pub expires_in_secs: u64,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body after a successful operator token login.
struct LoginResponse {
    /// Always `true` on this success path.
    #[schema(example = true)]
    ok: bool,
    /// Issued role (`operator` for token login).
    #[schema(example = "operator")]
    role: String,
    /// Post-login SPA landing view from operator preferences (`discover` on lookup failure).
    #[schema(example = "discover")]
    default_view: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body for `GET /api/auth/signin`: the ways this library lets people sign in.
pub struct SigninMethods {
    /// Whether the operator token may be entered in the SPA (only before an Owner exists).
    #[schema(example = false)]
    pub operator_token: bool,
    /// Enabled OIDC identity providers, in configuration order.
    pub oidc: Vec<SigninOidcProvider>,
    /// Integrations that accept their own credentials at sign-in.
    pub integrations: Vec<SigninIntegration>,
    /// Whether `daemon.auth.require_second_factor` is on, so clients can explain the enrollment step.
    #[schema(example = false)]
    pub require_second_factor: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// One OIDC identity provider offered on the sign-in page.
pub struct SigninOidcProvider {
    /// Provider id from `[auth.oidc.providers]`, used in `/api/auth/oidc/{id}/start`.
    #[schema(example = "google")]
    pub id: String,
    /// Button label.
    #[schema(example = "Google")]
    pub name: String,
    /// Known social preset the client may style (`google`, `github`, …), when the provider matches one.
    #[schema(example = "google")]
    pub preset: Option<String>,
    /// Whether an Owner can confirm operator access through it: only a provider that says when the person signed in can.
    #[schema(example = true)]
    pub can_step_up: bool,
}

impl SigninOidcProvider {
    /// Projects a configured provider onto the fields the sign-in page and the provider list expose.
    pub(crate) fn from_config(provider: &bookclerk_config::OidcProviderConfig) -> Self {
        Self {
            id: provider.id.clone(),
            name: provider.display_name().to_owned(),
            preset: provider.social_preset().map(str::to_owned),
            can_step_up: provider.can_step_up(),
        }
    }
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// One integration that signs people in with its own credentials.
pub struct SigninIntegration {
    /// Integration id, used in `/api/integrations/{id}/login`.
    #[schema(example = "audiobookshelf")]
    pub id: String,
    /// Button label.
    #[schema(example = "Audiobookshelf")]
    pub name: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body after a successful Owner elevation.
pub struct Elevated {
    /// Always `true` on this success path.
    #[schema(example = true)]
    pub ok: bool,
    /// Always `true`: the cookie the response sets is an elevated operator session.
    #[schema(example = true)]
    pub elevated: bool,
    /// Seconds until the elevated session expires.
    #[schema(example = 900)]
    pub expires_in_secs: u64,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body after a portal session was minted for a first-party user.
pub struct PortalSessionIssued {
    /// Always `true` on this success path.
    #[schema(example = true)]
    pub ok: bool,
    /// The user's role (`owner`, `administrator`, or `member`).
    #[schema(example = "member")]
    pub role: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
#[serde(untagged)]
// Documents the two shapes of the 200; the handler writes each one where it
// sets its cookie (`issue_portal_session`, `totp::after_password_verified`).
#[allow(dead_code)]
/// JSON body of a successful `POST /api/auth/password`.
pub enum PasswordLoginOutcome {
    /// The password was enough; the response sets the portal session cookie.
    Session(PortalSessionIssued),
    /// The user has an authenticator app, so a code is needed before a session is issued.
    Challenge(crate::totp::TotpChallenge),
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body after an operator session started impersonating a user.
pub struct ImpersonationStarted {
    /// Always `true` on this success path.
    #[schema(example = true)]
    pub ok: bool,
    /// The user the session now acts as.
    pub impersonating: AuthMeImpersonating,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body after the first Owner was created.
pub struct OwnerBootstrapped {
    /// Always `true` on this success path.
    #[schema(example = true)]
    pub ok: bool,
    /// `users.id` of the new Owner.
    #[schema(example = 1)]
    pub user_id: i64,
    /// Single-use claim ticket that signs the Owner in once (valid for seven days).
    #[schema(example = "5f1c9a2e-7b3d-4e6f-8a90-1b2c3d4e5f60")]
    pub claim_ticket: String,
    /// Invite link carrying the ticket, for the browser.
    #[schema(
        example = "https://books.example.com/invite?ticket=5f1c9a2e-7b3d-4e6f-8a90-1b2c3d4e5f60"
    )]
    pub invite_url: String,
    /// Login name the Owner signs in with, when one was given.
    #[schema(example = "casey")]
    pub login_name: Option<String>,
    /// Whether a password was set, so password sign-in works right away.
    #[schema(example = true)]
    pub has_password: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body after a password was set.
pub struct PasswordSet {
    /// Always `true` on this success path.
    #[schema(example = true)]
    pub ok: bool,
    /// Portal sessions of that user revoked by the change (the caller signs in again).
    #[schema(example = 2)]
    pub revoked_sessions: u64,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body for `GET /api/auth/sessions`.
pub struct SessionsResponse {
    /// The caller's sessions, newest first; empty for a Bearer-only caller, who has no session rows.
    pub sessions: Vec<SessionView>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
#[serde(tag = "kind", rename_all = "lowercase")]
/// One session in the caller's list, told apart by `kind`: an operator
/// session or a portal (user) session.
pub enum SessionView {
    /// An operator session (`kind` is `operator`).
    Operator(OperatorSessionView),
    /// A portal session (`kind` is `portal`).
    Portal(PortalSessionView),
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// An operator session as listed by `GET /api/auth/sessions`.
pub struct OperatorSessionView {
    /// Session id, for `DELETE /api/auth/sessions/{id}`.
    #[schema(example = 12)]
    pub id: i64,
    /// RFC 3339 time the session was created.
    #[schema(example = "2026-10-28T19:02:11Z")]
    pub created_at: String,
    /// RFC 3339 time of the last authenticated use, when any.
    #[schema(example = "2026-10-29T08:15:00Z")]
    pub last_used_at: Option<String>,
    /// RFC 3339 expiry.
    #[schema(example = "2026-11-04T19:02:11Z")]
    pub expires_at: String,
    /// Whether an Owner elevated into this session (rather than the operator token).
    #[schema(example = false)]
    pub elevated: bool,
    /// User the session is impersonating, when it is. Never set on the
    /// session making the request: while that session impersonates, the
    /// list shows the target's portal sessions instead.
    #[schema(example = 7)]
    pub impersonating_user_id: Option<i64>,
    /// Whether this is the session making the request.
    #[schema(example = false)]
    pub is_current: bool,
    /// Best-effort OS or client label from the User-Agent.
    #[schema(example = "Windows")]
    pub client_label: Option<String>,
    /// Best-effort device class (`desktop`, `mobile`, `tablet`, `api`).
    #[schema(example = "desktop")]
    pub device_type: Option<String>,
    /// Raw User-Agent captured when the session was created.
    #[schema(example = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Firefox/134.0")]
    pub user_agent: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// A portal (user) session as listed by `GET /api/auth/sessions`.
pub struct PortalSessionView {
    /// Session id, for `DELETE /api/auth/sessions/{id}`.
    #[schema(example = 31)]
    pub id: i64,
    /// RFC 3339 time the session was created.
    #[schema(example = "2026-10-28T19:02:11Z")]
    pub created_at: String,
    /// RFC 3339 expiry.
    #[schema(example = "2026-11-27T19:02:11Z")]
    pub expires_at: String,
    /// RFC 3339 time of the last authenticated use, when any.
    #[schema(example = "2026-10-29T08:15:00Z")]
    pub last_used_at: Option<String>,
    /// Whether this is the session making the request.
    #[schema(example = true)]
    pub is_current: bool,
    /// Best-effort OS or client label from the User-Agent.
    #[schema(example = "Android")]
    pub client_label: Option<String>,
    /// Best-effort device class (`desktop`, `mobile`, `tablet`, `api`).
    #[schema(example = "mobile")]
    pub device_type: Option<String>,
    /// Raw User-Agent captured when the session was created.
    #[schema(example = "Mozilla/5.0 (Linux; Android 15) Chrome/131.0 Mobile")]
    pub user_agent: Option<String>,
    /// How the session is used: `browser` for a browser session, `clerk`
    /// for a library card, whose `client_label` is the name the clerk gave
    /// itself, `player` for a player app's card (`/player`), whose
    /// `client_label` is the player password's label or the app's name,
    /// `person_sync` for a branch's link to the user's account here, which
    /// only keeps the user's own state in step and whose `client_label`
    /// is the branch's name.
    #[schema(example = "browser")]
    pub channel: bookclerk_library::PortalSessionKind,
}

/// Validates the operator token (throttled, constant-time) and issues a hashed session cookie.
#[utoipa::path(
    post,
    path = "/api/auth/login",
    request_body = LoginRequest,
    responses(
        (status = 200, description = "Signed in; the response sets the operator session cookie.", body = LoginResponse),
        (status = 401, description = "The token is wrong (`unauthorized`).", body = crate::http_error::ErrorJson, example = json!({"error": "unauthorized", "message": "Invalid operator token.", "status": 401})),
        (status = 403, description = "An Owner exists, so operator sign-in is off (`operator_login_disabled`); sign in as a user.", body = crate::http_error::ErrorJson, example = json!({"error": "operator_login_disabled", "message": "Operator token sign-in is unavailable after an Owner account exists. Open Bookclerk from the system tray, or elevate from an Owner session.", "status": 403})),
        (status = 429, description = "Too many attempts from this client; retry after `Retry-After` seconds.", body = LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
        (status = 500, description = "The library could not be read."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn login(
    State(state): State<Arc<AppState>>,
    ClientIp(client_key): ClientIp,
    headers: HeaderMap,
    Json(body): Json<LoginRequest>,
) -> Result<Response, StatusCode> {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    let default_view = default_view_for_subject(&library, OPERATOR_PREFS_KEY, None).await;
    if !auth.enabled {
        return Ok((
            StatusCode::OK,
            [(
                header::SET_COOKIE,
                format!("{SESSION_COOKIE}=disabled; Path=/; HttpOnly; SameSite=Lax; Max-Age=0"),
            )],
            Json(LoginResponse {
                ok: true,
                role: String::from("operator"),
                default_view,
            }),
        )
            .into_response());
    }
    // Locked-out clients are refused before the token is even compared.
    if let Some(retry_after) = auth.login_throttle_check(&client_key).await {
        return Ok(too_many_requests(retry_after));
    }

    if !auth.token_matches(body.token.trim()) {
        if let Some(retry_after) = auth.record_login_failure(&client_key).await {
            return Ok(too_many_requests(retry_after));
        }
        // Explicit JSON so the brand-error middleware keeps a precise message.
        return Ok(json_auth_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Invalid operator token.",
        ));
    }

    if spa_operator_token_allowed(&library).await? {
        auth.clear_login_failures(&client_key).await;
        return Ok(issue_operator_session(&state, &auth, default_view, &headers).await);
    }
    Ok(json_auth_error(
        StatusCode::FORBIDDEN,
        "operator_login_disabled",
        "Operator token sign-in is unavailable after an Owner account exists. Open Bookclerk from the system tray, or elevate from an Owner session.",
    ))
}

/// Whether the SPA may present operator-token sign-in (no active Owner yet).
///
/// # Arguments
///
/// * `library` - Open library store used to count active Owners.
///
/// # Returns
///
/// `true` when no active Owner exists.
///
/// # Errors
///
/// Returns 500 when the owner count query fails.
async fn spa_operator_token_allowed(
    library: &bookclerk_library::LibraryStore,
) -> Result<bool, StatusCode> {
    let owners = library
        .count_active_owners()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(owners == 0)
}

/// Public sign-in picker: operator-token availability, SSO IdPs, integration logins.
///
/// # Errors
///
/// Returns 500 when the owner-count query fails.
#[utoipa::path(
    get,
    path = "/api/auth/signin",
    responses(
        (status = 200, description = "The sign-in methods this library offers.", body = SigninMethods),
        (status = 500, description = "The library could not be read."),
    ),
)]
pub async fn signin_methods(State(state): State<Arc<AppState>>) -> Result<Response, StatusCode> {
    let library = state.library_snapshot().await;
    let operator_token = spa_operator_token_allowed(&library).await?;
    let cfg = state.config.read().await;
    let oidc = if cfg.auth.oidc.enabled {
        cfg.auth
            .oidc
            .enabled_providers()
            .into_iter()
            .map(SigninOidcProvider::from_config)
            .collect()
    } else {
        Vec::new()
    };
    drop(cfg);
    let integrations = state.integrations.read().await;
    let integrations = integrations
        .credential_login_providers()
        .into_iter()
        .map(|i| SigninIntegration {
            id: i.id().to_owned(),
            name: i.display_name().to_owned(),
        })
        .collect();
    Ok(Json(SigninMethods {
        operator_token,
        oidc,
        integrations,
        require_second_factor: crate::totp::require_second_factor(&state).await,
    })
    .into_response())
}

/// Mint a single-use tray Open Bookclerk ticket (Bearer, direct loopback only).
///
/// Returns a cryptographically random code and its lifetime. The durable
/// operator token stays in `Authorization`. Each call replaces any unused
/// ticket. The code is registered for log redaction (including percent-encoded
/// form). Lifetime comes from live `[daemon.auth] tray_handoff_ttl_secs`
/// (default 180, clamped to 30..=900).
///
/// # Errors
///
/// Returns 403 when the request is not a direct loopback call, 401 when Bearer
/// does not match, or 429 when this client is locked out.
#[utoipa::path(
    post,
    path = "/api/auth/tray-handoff/prepare",
    security(("operatorToken" = [])),
    responses(
        (status = 200, description = "A single-use tray ticket.", body = TrayHandoffPrepareResponse),
        (status = 204, description = "Operator authentication is off, so no ticket is needed."),
        (status = 401, description = "The Bearer token is missing or wrong."),
        (status = 403, description = "The request did not come straight from loopback."),
        (status = 429, description = "Too many failed attempts from this client; retry after `Retry-After` seconds.", body = LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
    ),
)]
pub async fn tray_handoff_prepare(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    ClientIp(client_key): ClientIp,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    refuse_non_direct_loopback(addr, &headers)?;
    let auth = state.auth_snapshot().await;
    if !auth.enabled {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    if let Some(retry_after) = auth.login_throttle_check(&client_key).await {
        return Ok(too_many_requests(retry_after));
    }
    if !authorize_operator_bearer_only(&auth, &headers) {
        if let Some(retry_after) = auth.record_login_failure(&client_key).await {
            return Ok(too_many_requests(retry_after));
        }
        return Err(StatusCode::UNAUTHORIZED);
    }
    auth.clear_login_failures(&client_key).await;
    let (code, expires_in_secs) = mint_tray_handoff(&state, TrayHandoffHolder::AnyoneHere).await;
    tracing::debug!(expires_in_secs, "tray handoff ticket minted");
    Ok(Json(TrayHandoffPrepareResponse {
        code,
        expires_in_secs,
        origin: sign_in_origin(&state.bound_addrs.read().await),
    })
    .into_response())
}

/// Consume the pending tray ticket and set a localhost operator session cookie.
///
/// Direct loopback only (TCP peer, localhost `Host`, no forwarded headers).
/// Requires the one-time `code` from prepare; `?token=` is ignored and cannot
/// mint a session. Wrong or missing codes do not consume the slot. On Linux
/// a code the tray opened a browser with works only for programs of the user
/// the daemon runs as; another user who read it from the list of running
/// programs is refused.
///
/// # Errors
///
/// Returns 403 when the request is not a direct loopback call or the code does
/// not match a still-valid ticket.
#[utoipa::path(
    get,
    path = "/api/auth/tray-handoff",
    params(TrayHandoffQuery),
    responses(
        (status = 307, description = "Redirects into the app with a localhost operator session."),
        (status = 403, description = "The ticket is missing, used, another user's, or not from loopback."),
    ),
)]
pub async fn tray_handoff(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    local: Option<Extension<LocalAddr>>,
    Query(query): Query<TrayHandoffQuery>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    refuse_non_direct_loopback(addr, &headers)?;

    let auth = state.auth_snapshot().await;

    if !auth.enabled {
        let mut res = Redirect::temporary("/").into_response();
        res.headers_mut().insert(
            header::SET_COOKIE,
            HeaderValue::from_static(
                "bookclerk_operator_session=disabled; Path=/; HttpOnly; SameSite=Lax; Max-Age=0",
            ),
        );
        return Ok(with_no_referrer(res));
    }

    let presented = query.code.as_deref().unwrap_or("");
    let connection = Connection {
        peer: addr,
        local: local.map(|Extension(LocalAddr(local))| local),
    };
    if !consume_tray_handoff(&state, presented, connection).await {
        tracing::warn!("tray handoff refused: no matching ticket");
        return Err(StatusCode::FORBIDDEN);
    }

    let client = classify_session_client(None, false); // tray has no browser UA
    let flags = session_cookie_flags(None);
    let cookie =
        persist_operator_session_cookie_with_flags(&state, &auth, Some(&client), &flags).await;
    let mut res = Redirect::temporary("/").into_response();
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        res.headers_mut().insert(header::SET_COOKIE, value);
    }
    tracing::info!("tray handoff accepted; session cookie set");
    Ok(with_no_referrer(res))
}

/// One-time `code` from prepare; extra query keys such as `token` are ignored.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[doc(hidden)]
pub struct TrayHandoffQuery {
    /// Presented handoff code; missing or empty fails closed without consuming the slot.
    code: Option<String>,
}

/// JSON returned to the tray after a successful prepare.
#[derive(Debug, Serialize, utoipa::ToSchema)]
struct TrayHandoffPrepareResponse {
    /// Single-use loopback handoff code for `GET /api/auth/tray-handoff?code=`.
    #[schema(example = "9b4f1c2e-3d5a-4b6c-8e7f-0a1b2c3d4e5f")]
    code: String,
    /// Seconds until this ticket expires (matches the in-process deadline).
    #[schema(example = 180)]
    expires_in_secs: u64,
    /// Origin the link goes on, an address only this daemon answers at.
    /// Absent when the daemon listens on no loopback address.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "http://localhost:8787")]
    origin: Option<String>,
}

/// A one-time sign-in for the browser of the daemon's own user.
#[derive(Debug)]
#[doc(hidden)]
pub struct OwnBrowserSignIn {
    /// The one-time code.
    pub code: String,
    /// How many seconds it works.
    pub expires_in_secs: u64,
    /// Origin the link goes on; see [`sign_in_origin`].
    pub origin: Option<String>,
}

/// Makes the code the daemon's own tray opens a browser with.
///
/// # Arguments
///
/// * `state` - The daemon.
///
/// # Returns
///
/// The code and where to open it, or `None` when operator
/// authentication is off and no sign-in is needed.
pub async fn own_browser_sign_in(state: &AppState) -> Option<OwnBrowserSignIn> {
    if !state.auth_snapshot().await.enabled {
        return None;
    }
    let (code, expires_in_secs) = mint_tray_handoff(state, TrayHandoffHolder::DaemonUser).await;
    Some(OwnBrowserSignIn {
        code,
        expires_in_secs,
        origin: sign_in_origin(&state.bound_addrs.read().await),
    })
}

/// Replace the in-process tray ticket with a fresh hashed code and deadline.
async fn mint_tray_handoff(state: &AppState, holder: TrayHandoffHolder) -> (String, u64) {
    let ttl_secs = state
        .config
        .read()
        .await
        .daemon
        .auth
        .tray_handoff_ttl_secs_clamped();
    let code = generate_tray_handoff_code();
    register_temporary_secret(&code);
    let ticket = TrayHandoffTicket {
        code_hash: hash_token(&code),
        deadline: Instant::now() + Duration::from_secs(ttl_secs),
        holder,
    };
    *state.tray_handoff.lock().await = Some(ticket);
    (code, ttl_secs)
}

/// 32-byte CSPRNG code, lowercase hex (URL-safe; registered for log redaction).
fn generate_tray_handoff_code() -> String {
    let mut bytes = [0u8; 32];
    rand::Rng::fill_bytes(
        &mut rand::rand_core::UnwrapErr(rand::rngs::SysRng),
        &mut bytes,
    );
    const HEX: &[u8] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in &bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xf) as usize] as char);
    }
    out
}

/// Both ends of the connection a sign-in code came in on.
#[derive(Debug, Clone, Copy)]
struct Connection {
    /// The browser's end.
    peer: SocketAddr,
    /// The daemon's end, when the listener recorded it.
    local: Option<SocketAddr>,
}

impl Connection {
    /// Whether a program of the user the daemon runs as made it.
    ///
    /// Asked of the kernel's list of connections on Linux, and refused
    /// when that does not say. Other systems offer no such list to an
    /// ordinary program; there the tray keeps the code off command lines
    /// other users can read, so every connection passes.
    fn is_from_daemon_user(self) -> bool {
        #[cfg(target_os = "linux")]
        {
            self.local
                .is_some_and(|local| crate::peer_user::is_own_user(self.peer, local))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (self.peer, self.local);
            true
        }
    }
}

/// Take a still-valid tray ticket whose hash matches `presented` (single use).
///
/// Missing, expired, or mismatched codes fail closed. A mismatch does not
/// consume the slot so a racing GET without the code cannot steal it, and
/// neither does another user's program that has the code.
async fn consume_tray_handoff(state: &AppState, presented: &str, from: Connection) -> bool {
    if presented.is_empty() {
        return false;
    }
    let presented_hash = hash_token(presented);
    let mut slot = state.tray_handoff.lock().await;
    match slot.as_ref() {
        Some(ticket) if Instant::now() < ticket.deadline => {
            if !constant_time_eq(presented_hash.as_bytes(), ticket.code_hash.as_bytes()) {
                return false;
            }
            if ticket.holder == TrayHandoffHolder::DaemonUser && !from.is_from_daemon_user() {
                tracing::warn!(peer = %from.peer, "tray sign-in code presented by another user's program");
                return false;
            }
            *slot = None;
            true
        }
        _ => {
            *slot = None;
            false
        }
    }
}

/// Keep the one-time code out of the next document's `Referer`.
fn with_no_referrer(mut res: Response) -> Response {
    res.headers_mut().insert(
        HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("no-referrer"),
    );
    res
}

/// Persists a hashed operator session and returns the Set-Cookie success response.
async fn issue_operator_session(
    state: &AppState,
    auth: &OperatorAuthState,
    default_view: String,
    headers: &HeaderMap,
) -> Response {
    let client = session_client_from_headers(headers);
    let cookie = persist_operator_session_cookie_with_client(state, auth, Some(&client)).await;
    (
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(LoginResponse {
            ok: true,
            role: String::from("operator"),
            default_view,
        }),
    )
        .into_response()
}

/// Mints a session id, stores only its hash, and formats the HttpOnly cookie; persist errors are logged and lookup later fails closed.
async fn persist_operator_session_cookie_with_client(
    state: &AppState,
    auth: &OperatorAuthState,
    client: Option<&SessionClientInfo>,
) -> String {
    let flags = {
        let cfg = state.config.read().await;
        session_cookie_flags(cfg.integrations.effective_public_origin())
    };
    persist_operator_session_cookie_with_flags(state, auth, client, &flags).await
}

/// Like [`persist_operator_session_cookie_with_client`] with caller-supplied cookie flags.
///
/// Tray handoff uses loopback HTTP flags (`session_cookie_flags(None)`) so a
/// configured HTTPS `public_origin` does not add `Secure` on `http://localhost`.
async fn persist_operator_session_cookie_with_flags(
    state: &AppState,
    auth: &OperatorAuthState,
    client: Option<&SessionClientInfo>,
    flags: &str,
) -> String {
    let session_id = Uuid::new_v4().to_string();
    let token_hash = hash_token(&session_id);
    let expires = Utc::now()
        + ChronoDuration::from_std(auth.session_ttl).unwrap_or_else(|_| ChronoDuration::hours(12));
    let library = state.library_snapshot().await;
    if let Err(err) = library
        .insert_operator_session_with_client(&token_hash, expires, client)
        .await
    {
        tracing::error!(error = %err, "failed to persist operator session");
    }
    let _ = library.prune_expired_operator_sessions().await;
    let max_age = auth.session_ttl.as_secs();
    format!("{SESSION_COOKIE}={session_id}; {flags}; Max-Age={max_age}")
}

/// Mints an operator session cookie for tests (does not use SPA token login).
///
/// # Arguments
///
/// * `state` - Daemon app state with an operator auth snapshot.
///
/// # Returns
///
/// `bookclerk_operator_session=…` cookie pair for a `Cookie` header.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub async fn operator_session_cookie(state: &AppState) -> String {
    let auth = state.auth_snapshot().await;
    let header = persist_operator_session_cookie_with_client(state, &auth, None).await;
    header
        .split(';')
        .next()
        .unwrap_or(&header)
        .trim()
        .to_string()
}
/// Classifies the caller as browser vs API from User-Agent and Bearer presence.
pub(crate) fn session_client_from_headers(headers: &HeaderMap) -> SessionClientInfo {
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok());
    // Bearer-only / missing UA → treat as API client.
    let is_api = ua.is_none() || bearer_token(headers).is_some();
    classify_session_client(ua, is_api)
}

/// Portal password login failure (unknown user, missing hash, or mismatch).
fn invalid_login_or_password() -> Response {
    json_auth_error(
        StatusCode::UNAUTHORIZED,
        "invalid_credentials",
        "Invalid login or password.",
    )
}

/// Builds a 429 JSON body with `Retry-After` in whole seconds (at least 1).
#[doc(hidden)]
pub fn too_many_requests(retry_after: Duration) -> Response {
    let secs = retry_after.as_secs().max(1);
    let mut res = (
        StatusCode::TOO_MANY_REQUESTS,
        Json(LoginThrottled {
            error: "too_many_requests",
            message: format!(
                "Too many failed login attempts. Try again in {secs} second{}.",
                if secs == 1 { "" } else { "s" }
            ),
            status: StatusCode::TOO_MANY_REQUESTS.as_u16(),
            retry_after_secs: secs,
        }),
    )
        .into_response();
    if let Ok(value) = HeaderValue::from_str(&secs.to_string()) {
        res.headers_mut().insert(header::RETRY_AFTER, value);
    }
    res
}

/// Revokes hashed operator and portal sessions and clears both cookies.
#[utoipa::path(
    post,
    path = "/api/auth/logout",
    responses(
        (status = 200, description = "Signed out; both session cookies are cleared.", body = OkResponse),
        (status = 503, description = "A library card's session could not be ended (`sign_out_failed`); the card is still signed in, so try again. Clearing cookies does not end a card.", body = crate::http_error::ErrorJson),
    ),
)]
pub async fn logout(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let library = state.library_snapshot().await;
    if let Some(session_id) = session_id_from_headers(&headers) {
        let hash = hash_token(&session_id);
        if let Err(err) = library.delete_operator_session(&hash).await {
            tracing::warn!(error = %err, "failed to revoke operator session");
        }
        if let Err(err) = library.end_parked_portal_session(&hash).await {
            tracing::warn!(error = %err, "failed to end the session impersonation set aside");
        }
    }
    if let Some(portal_raw) = cookie_value(&headers, PORTAL_SESSION_COOKIE) {
        let hash = hash_token(&portal_raw);
        if let Err(err) = library.delete_portal_session(&hash).await {
            tracing::warn!(error = %err, "failed to revoke portal session on operator logout");
        }
    }
    // A clerk signing itself out ends its own library card.
    if let Some(token) = crate::clerk_token::clerk_token_from_headers(&headers) {
        match library.delete_clerk_session(&hash_token(token)).await {
            Ok(true) => {
                let _ = library
                    .insert_security_audit_event("clerk", "clerk_sign_out", None)
                    .await;
            }
            Ok(false) => {}
            Err(err) => {
                // Unlike a browser, whose cookies are cleared below, a card
                // stays signed in until its row is gone: say so.
                tracing::warn!(error = %err, "failed to end a clerk session");
                return json_auth_error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "sign_out_failed",
                    "The library card could not be signed out. Try again.",
                );
            }
        }
    }
    let flags = {
        let cfg = state.config.read().await;
        session_cookie_flags(cfg.integrations.effective_public_origin())
    };
    let mut hdrs = HeaderMap::new();
    for cookie in [
        format!("{SESSION_COOKIE}=; {flags}; Max-Age=0"),
        format!("{PORTAL_SESSION_COOKIE}=; {flags}; Max-Age=0"),
    ] {
        if let Ok(v) = header::HeaderValue::from_str(&cookie) {
            hdrs.append(header::SET_COOKIE, v);
        }
    }
    (StatusCode::OK, hdrs, Json(OkResponse::OK)).into_response()
}

/// Whether the caller may see prices and store links, as Discover decides
/// it ([`crate::patron_scopes::caller_may`]).
async fn sees_prices(state: &AppState, headers: &HeaderMap) -> bool {
    crate::patron_scopes::caller_may(
        state,
        headers,
        bookclerk_control_plane::MemberControl::SeePrices,
    )
    .await
}

/// Where the library keeps books, as the app needs to know it: whether to
/// offer acquiring and playing at all.
///
/// A library that cannot say offers both, as it would have without asking:
/// each request then answers for itself.
///
/// # Arguments
///
/// * `library` - The library.
/// * `files_dir` - This install's files directory, which names this node.
async fn storage_of(library: &LibraryStore, files_dir: Option<&Path>) -> StorageReach {
    let unknown = StorageReach {
        anywhere: true,
        here: true,
    };
    let Some(files_dir) = files_dir else {
        return unknown;
    };
    let node = match bookclerk_control_plane::load_or_create_node_identity(files_dir) {
        Ok(identity) => identity.node_id,
        Err(err) => {
            tracing::warn!(error = %err, "no node identity to look storage up by");
            return unknown;
        }
    };
    match timeout(AUTH_DB_TIMEOUT, storage_reach(library, &node)).await {
        Ok(Ok(reach)) => reach,
        Ok(Err(err)) => {
            tracing::warn!(error = %err, "could not read where books are stored");
            unknown
        }
        Err(_) => {
            tracing::warn!("reading where books are stored took too long");
            unknown
        }
    }
}

/// Resolves the caller and returns `/me` JSON; unauthenticated callers get 401.
#[utoipa::path(
    get,
    path = "/api/auth/me",
    security(("operatorToken" = []), ("operatorSession" = []), ("portalSession" = [])),
    responses(
        (status = 200, description = "Who the caller is (operator, portal user, or impersonation).", body = AuthMeResponse, headers(("bookclerk-live-marks" = Option<String>, description = "Where each topic of the caller's live socket stands, as `topic=mark` pairs between commas. The socket's first frame carries the same marks, so a page can tell what changed since this answer."))),
        (status = 401, description = "Nobody is signed in: the same body with `authenticated` false, so the app can show the sign-in screen.", body = AuthMeResponse, example = json!({"authenticated": false, "default_view": "discover", "can_acquire": false, "elevated": false, "administers_nodes": false, "see_prices": false, "acquires_books": false, "plays_books": false})),
        (status = 503, description = "The session, or the user it belongs to, could not be checked because the library did not answer in time. The response carries `Retry-After`; ask again rather than showing the sign-in screen.", body = crate::http_error::ErrorJson, headers(("Retry-After" = u64, description = "Seconds to wait before asking again.")), example = json!({"error": "session_check_unavailable", "message": "Your sign-in could not be checked yet. Try again in a moment.", "status": 503})),
    ),
)]
pub async fn me(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    // Read before the answer: the page's panels read after it, so what these
    // marks say is never newer than what a panel shows.
    let marks = bookclerkd_core::live::marks_header(&state, &headers).await;
    let mut answer = me_answer(state, headers).await;
    if let Some(marks) = marks.filter(|_| answer.status() == StatusCode::OK) {
        answer
            .headers_mut()
            .insert(bookclerkd_core::live::MARKS_HEADER, marks);
    }
    answer
}

/// The answer of [`me`], without the live marks.
async fn me_answer(state: Arc<AppState>, headers: HeaderMap) -> Response {
    let auth = state.auth_snapshot().await;

    if !auth.enabled {
        let library = state.library_snapshot().await;
        let default_view = default_view_for_subject(&library, OPERATOR_PREFS_KEY, None).await;
        let storage =
            storage_of(&library, crate::profile::files_dir(&state).await.as_deref()).await;
        return (
            StatusCode::OK,
            Json(AuthMeResponse {
                authenticated: true,
                role: Some(String::from("operator")),
                default_view,
                can_acquire: true,
                elevated: false,
                administers_nodes: true,
                impersonating: None,
                portal: None,
                user: None,
                second_factor: None,
                see_prices: true,
                acquires_books: storage.anywhere,
                plays_books: storage.here,
            }),
        )
            .into_response();
    }

    let files_dir = crate::profile::files_dir(&state).await;

    let operator = match resolve_operator_session(&state, &auth, &headers).await {
        Ok(operator) => operator,
        Err(refusal) => return refusal.into_response(),
    };
    if let Some(op) = operator {
        let library = state.library_snapshot().await;
        let storage = storage_of(&library, files_dir.as_deref()).await;
        // Impersonation: expose the target user's role/permissions/views so the
        // SPA matches a normal user session (stop banner uses `impersonating`).
        if let Some(target_id) = op.impersonating_user_id {
            let (impersonating, prefs_key, identity_id) =
                impersonation_me_fields(&library, target_id, op.expires_at).await;
            let default_view = default_view_for_subject(&library, &prefs_key, identity_id).await;
            let (role, can_acquire, user, portal) =
                match impersonation_caller_identity(&library, target_id).await {
                    Ok(caller) => caller,
                    Err(refusal) => return refusal.into_response(),
                };
            // A missing or disabled target administers nothing.
            let administers_nodes =
                user.is_some() && user_administers_nodes(&library, &role, target_id).await;
            return (
                StatusCode::OK,
                Json(AuthMeResponse {
                    authenticated: true,
                    role: Some(role),
                    default_view,
                    can_acquire,
                    elevated: false,
                    administers_nodes,
                    impersonating: Some(impersonating),
                    portal,
                    user: match user {
                        Some(u) => Some(
                            attach_avatar_fields(&library, &state.covers, u, files_dir.as_deref())
                                .await,
                        ),
                        None => None,
                    },
                    second_factor: second_factor_for(&state, &library, Some(target_id)).await,
                    see_prices: sees_prices(&state, &headers).await,
                    acquires_books: storage.anywhere,
                    plays_books: storage.here,
                }),
            )
                .into_response();
        }
        let default_view = default_view_for_subject(&library, OPERATOR_PREFS_KEY, None).await;
        let user = if let Some(uid) = op.elevated_from_user_id {
            match timeout(AUTH_DB_TIMEOUT, library.get_user(uid)).await {
                Ok(Ok(Some(u))) => Some(
                    attach_avatar_fields(
                        &library,
                        &state.covers,
                        auth_me_user(&u),
                        files_dir.as_deref(),
                    )
                    .await,
                ),
                _ => None,
            }
        } else {
            None
        };
        return (
            StatusCode::OK,
            Json(AuthMeResponse {
                authenticated: true,
                role: Some(String::from("operator")),
                default_view,
                can_acquire: true,
                elevated: op.elevated_from_user_id.is_some(),
                administers_nodes: true,
                impersonating: None,
                portal: None,
                user,
                second_factor: None,
                see_prices: true,
                acquires_books: storage.anywhere,
                plays_books: storage.here,
            }),
        )
            .into_response();
    }

    if authorize_operator_bearer_only(&auth, &headers) {
        let library = state.library_snapshot().await;
        let default_view = default_view_for_subject(&library, OPERATOR_PREFS_KEY, None).await;
        let storage = storage_of(&library, files_dir.as_deref()).await;
        return (
            StatusCode::OK,
            Json(AuthMeResponse {
                authenticated: true,
                role: Some(String::from("operator")),
                default_view,
                can_acquire: true,
                elevated: false,
                administers_nodes: true,
                impersonating: None,
                portal: None,
                user: None,
                second_factor: None,
                see_prices: true,
                acquires_books: storage.anywhere,
                plays_books: storage.here,
            }),
        )
            .into_response();
    }

    let library = state.library_snapshot().await;
    let identity = match portal_lookup_from_headers(&library, &headers).await {
        PortalLookup::SignedIn(identity) => Some(identity),
        // Not a 401: the app would show the sign-in screen for a session
        // that is fine and only could not be checked yet.
        PortalLookup::Unavailable => return session_check_unavailable(),
        PortalLookup::SignedOut => None,
    };
    if let Some(identity) = identity {
        let (role, can_acquire, user, prefs_key) =
            match resolve_portal_caller_identity(&library, &identity).await {
                Ok(caller) => caller,
                // Not a Member's answer: the app would hide what the
                // person may do until it asks again.
                Err(refusal) => return refusal.into_response(),
            };
        let administers_nodes = match identity.user_id {
            Some(user_id) => user_administers_nodes(&library, &role, user_id).await,
            None => false,
        };
        let default_view = default_view_for_subject(&library, &prefs_key, Some(identity.id)).await;
        let storage = storage_of(&library, files_dir.as_deref()).await;
        return (
            StatusCode::OK,
            Json(AuthMeResponse {
                authenticated: true,
                role: Some(role),
                default_view,
                can_acquire,
                elevated: false,
                administers_nodes,
                impersonating: None,
                portal: Some(PortalMeInfo {
                    identity_id: identity.id,
                    provider: identity.provider,
                    external_user_id: identity.external_user_id,
                    label: identity.label,
                }),
                user: match user {
                    Some(u) => Some(
                        attach_avatar_fields(&library, &state.covers, u, files_dir.as_deref())
                            .await,
                    ),
                    None => None,
                },
                second_factor: second_factor_for(&state, &library, identity.user_id).await,
                see_prices: sees_prices(&state, &headers).await,
                acquires_books: storage.anywhere,
                plays_books: storage.here,
            }),
        )
            .into_response();
    }

    (
        StatusCode::UNAUTHORIZED,
        Json(AuthMeResponse {
            authenticated: false,
            role: None,
            default_view: String::from("discover"),
            can_acquire: false,
            elevated: false,
            administers_nodes: false,
            impersonating: None,
            portal: None,
            user: None,
            second_factor: None,
            see_prices: false,
            acquires_books: false,
            plays_books: false,
        }),
    )
        .into_response()
}

/// Host MFA policy plus this user's TOTP / passkey enrollment.
///
/// # Arguments
///
/// * `state` - Reads `daemon.auth.require_second_factor`.
/// * `library` - Loads the user row and passkey count.
/// * `user_id` - First-party user on the portal (or impersonated) session.
async fn second_factor_for(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    user_id: Option<i64>,
) -> Option<AuthSecondFactor> {
    let user_id = user_id?;
    let required = crate::totp::require_second_factor(state).await;
    let totp = match library.get_user(user_id).await {
        Ok(Some(u)) => u.totp_enabled,
        _ => false,
    };
    let passkey_count = library
        .count_webauthn_credentials(user_id)
        .await
        .unwrap_or(0);
    Some(AuthSecondFactor {
        required,
        totp,
        passkey_count,
        enrolled: totp || passkey_count > 0,
    })
}

/// Sets the stored-upload, SSO picture and email-problem fields on a `/me`
/// user object.
///
/// # Arguments
///
/// * `library` - Store holding the user's linked identities.
/// * `covers` - Signs each SSO picture's same-origin `picture_path`.
/// * `user` - The `/me` object to fill.
/// * `files_dir` - Where uploaded avatars live, when known.
pub(crate) async fn attach_avatar_fields(
    library: &bookclerk_library::LibraryStore,
    covers: &crate::covers::CoverService,
    mut user: AuthMeUser,
    files_dir: Option<&std::path::Path>,
) -> AuthMeUser {
    user.has_avatar = files_dir.is_some_and(|dir| crate::profile::avatar_exists(dir, user.id));
    user.email_problem = match user.email.as_deref() {
        Some(address) => library
            .account_address_problem(user.id, address)
            .await
            .unwrap_or_else(|err| {
                tracing::warn!(error = %err, "could not read an address's delivery reports");
                None
            })
            .map(|report| report.kind.wire_name().to_string()),
        None => None,
    };
    user.sso_pictures = library
        .list_user_sso_pictures(user.id)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|p| AuthSsoPicture {
            identity_id: p.identity_id,
            provider: p.provider,
            picture_path: covers.thumb_src(&p.picture_url),
            picture_url: p.picture_url,
            last_used_at: p.last_used_at.map(|t| t.to_rfc3339()),
        })
        .collect();
    user
}

/// Loads the subject's default SPA view, falling back to `discover` on timeout or error.
async fn default_view_for_subject(
    library: &bookclerk_library::LibraryStore,
    subject_key: &str,
    identity_id: Option<i64>,
) -> String {
    match timeout(
        AUTH_DB_TIMEOUT,
        library.get_user_preferences_or_default(subject_key, identity_id),
    )
    .await
    {
        Ok(Ok(prefs)) => normalize_default_view(&prefs.default_view),
        Ok(Err(err)) => {
            tracing::warn!(error = %err, "default view lookup failed");
            String::from("discover")
        }
        Err(_) => {
            tracing::warn!("default view lookup timed out");
            String::from("discover")
        }
    }
}

/// Whole seconds from now until `expires_at`, `0` once it has passed.
fn seconds_until(expires_at: chrono::DateTime<Utc>) -> u64 {
    u64::try_from((expires_at - Utc::now()).num_seconds()).unwrap_or(0)
}

/// Banner, prefs key, and portal identity for an impersonated user (DB misses yield `None` fields).
///
/// `expires_at` is when the operator session impersonating them ends.
async fn impersonation_me_fields(
    library: &bookclerk_library::LibraryStore,
    user_id: i64,
    expires_at: chrono::DateTime<Utc>,
) -> (AuthMeImpersonating, String, Option<i64>) {
    let display_name = match timeout(AUTH_DB_TIMEOUT, library.get_user(user_id)).await {
        Ok(Ok(Some(u))) => u.display_name,
        _ => None,
    };
    let identity_id = match timeout(
        AUTH_DB_TIMEOUT,
        library.first_portal_identity_for_user(user_id),
    )
    .await
    {
        Ok(Ok(Some(id))) => Some(id.id),
        _ => None,
    };
    (
        AuthMeImpersonating {
            user_id,
            display_name,
            expires_in_secs: seconds_until(expires_at),
        },
        user_prefs_key(user_id),
        identity_id,
    )
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// JSON body for Owner password re-auth before issuing an elevated operator cookie.
pub struct ElevateRequest {
    /// Owner account password (re-authentication).
    #[schema(example = "correct horse battery staple")]
    pub password: String,
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// JSON body naming the first-party user to impersonate.
pub struct ImpersonateRequest {
    /// Target `users.id` to impersonate.
    #[schema(example = 7)]
    pub user_id: i64,
}

/// Owner portal session + password re-auth → short-lived elevated operator cookie.
#[utoipa::path(
    post,
    path = "/api/auth/elevate",
    request_body = ElevateRequest,
    security(("operatorToken" = []), ("operatorSession" = []), ("portalSession" = [])),
    responses(
        (status = 200, description = "Elevated; the response sets a short-lived operator cookie.", body = Elevated),
        (status = 401, description = "No portal session is signed in, or the password is wrong."),
        (status = 403, description = "The caller is not an Owner, or the Owner has no password to check."),
        (status = 400, description = "Operator auth is off, or the password is empty."),
        (status = 409, description = "The caller is already an operator."),
        (status = 429, description = "Too many wrong passwords from this client or for this Owner; retry after `Retry-After` seconds.", body = LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
        (status = 500, description = "The password hash could not be read, or the elevated session could not be stored."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn elevate(
    State(state): State<Arc<AppState>>,
    ClientIp(client_key): ClientIp,
    headers: HeaderMap,
    Json(body): Json<ElevateRequest>,
) -> Result<Response, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    if !auth.enabled {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    if authorize_operator(&state, &auth, &headers).await? {
        return Err(StatusCode::CONFLICT.into());
    }
    // Locked-out clients are refused before the session or password is checked.
    if let Some(retry_after) = auth.login_throttle_check(&client_key).await {
        return Ok(too_many_requests(retry_after));
    }
    let library = state.library_snapshot().await;
    let identity = require_portal_identity(&library, &headers).await?;
    let (role, _, user, _) = resolve_portal_caller_identity(&library, &identity).await?;
    if role != "owner" {
        return Err(StatusCode::FORBIDDEN.into());
    }
    let Some(user) = user else {
        return Err(StatusCode::FORBIDDEN.into());
    };
    let password = body.password.as_str();
    if password.is_empty() {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let hash = library
        .get_user_password_hash(user.id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let Some(hash) = hash else {
        let _ = library
            .insert_security_audit_event(
                &format!("user:{}", user.id),
                "elevate_failed",
                Some(r#"{"reason":"no_password"}"#),
            )
            .await;
        return Err(StatusCode::FORBIDDEN.into());
    };
    // The account bucket (shared with every other password re-check) catches
    // guesses spread across addresses; the client bucket is checked above.
    // Only the account bucket is cleared on success: the client bucket is
    // shared with the other sign-in routes, and a successful elevation must
    // not reset their count for this address.
    match recheck_account_password(&auth, user.id, password, &hash).await? {
        PasswordRecheck::Matched => {}
        PasswordRecheck::Locked(retry_after) => return Ok(too_many_requests(retry_after)),
        PasswordRecheck::Wrong { locked } => {
            let _ = library
                .insert_security_audit_event(
                    &format!("user:{}", user.id),
                    "elevate_failed",
                    Some(r#"{"reason":"bad_password"}"#),
                )
                .await;
            let client_locked = auth.record_login_failure(&client_key).await;
            if let Some(retry_after) = client_locked.max(locked) {
                return Ok(too_many_requests(retry_after));
            }
            return Err(StatusCode::UNAUTHORIZED.into());
        }
    }
    Ok(issue_elevation(&state, &library, user.id, &headers).await?)
}

/// Result of re-checking a signed-in user's password under the account throttle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub enum PasswordRecheck {
    /// The password matched; the account's failure count was cleared.
    Matched,
    /// The password was wrong and the failure was counted.
    Wrong {
        /// Lockout length when this failure reached the cap, `None` while under it.
        locked: Option<Duration>,
    },
    /// The account is locked out; the password was not checked.
    Locked(Duration),
}

impl PasswordRecheck {
    /// The plain status a re-check gate answers with.
    ///
    /// # Errors
    ///
    /// Returns 401 for a wrong password under the cap and 429 once the account
    /// is locked (by this miss or an earlier one).
    pub(crate) fn into_gate_result(self) -> Result<(), StatusCode> {
        match self {
            Self::Matched => Ok(()),
            Self::Wrong { locked: None } => Err(StatusCode::UNAUTHORIZED),
            Self::Wrong { locked: Some(_) } | Self::Locked(_) => Err(StatusCode::TOO_MANY_REQUESTS),
        }
    }
}

/// Verifies a signed-in user's password against `hash` under the account throttle.
///
/// A locked account is refused before the (slow) hash comparison. Each
/// attempt is counted before the comparison runs, so concurrent guesses
/// cannot all slip past the cap while the hash is being checked; a match then
/// clears the account's count. The check runs to its end even when the
/// request is dropped, so an attempt never stays counted unchecked.
///
/// # Arguments
///
/// * `auth` - Operator auth state holding the throttle buckets.
/// * `user_id` - The account whose password is checked.
/// * `password` - The password the caller presented.
/// * `hash` - The account's stored password hash.
///
/// # Returns
///
/// Whether the password matched, was wrong, or was not checked because the
/// account is locked out.
///
/// # Errors
///
/// Returns 500 when the hash cannot be checked: it cannot be parsed, or the
/// host is too busy. The attempt does not count then.
#[doc(hidden)]
pub async fn recheck_account_password(
    auth: &Arc<OperatorAuthState>,
    user_id: i64,
    password: &str,
    hash: &str,
) -> Result<PasswordRecheck, StatusCode> {
    let auth = Arc::clone(auth);
    let password = zeroize::Zeroizing::new(password.to_owned());
    let hash = hash.to_owned();
    let checked = bookclerk_config::task::spawn(async move {
        let key = password_throttle_key(user_id);
        let attempt = match auth.begin_login_attempt(&key).await {
            Ok(attempt) => attempt,
            Err(retry_after) => return Ok(PasswordRecheck::Locked(retry_after)),
        };
        match check_password(&password, Some(&hash)).await {
            Ok(true) => {
                auth.clear_login_failures(&key).await;
                Ok(PasswordRecheck::Matched)
            }
            Ok(false) => Ok(PasswordRecheck::Wrong {
                locked: attempt.lockout(),
            }),
            Err(_) => {
                auth.withdraw_login_attempt(&attempt).await;
                Err(StatusCode::INTERNAL_SERVER_ERROR)
            }
        }
    });
    checked
        .await
        .unwrap_or(Err(StatusCode::INTERNAL_SERVER_ERROR))
}

/// Mint a short-lived elevated operator cookie for an Owner.
///
/// # Errors
///
/// Returns the HTTP status the route answers with when the caller is not allowed, the request is malformed or the store fails.
#[doc(hidden)]
pub async fn issue_elevation(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    user_id: i64,
    headers: &HeaderMap,
) -> Result<Response, StatusCode> {
    let session_id = Uuid::new_v4().to_string();
    let token_hash = hash_token(&session_id);
    let expires = Utc::now()
        + ChronoDuration::from_std(ELEVATION_TTL).unwrap_or_else(|_| ChronoDuration::minutes(15));
    let client = session_client_from_headers(headers);
    library
        .insert_elevated_operator_session_with_client(&token_hash, expires, user_id, Some(&client))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let _ = library
        .insert_security_audit_event(
            &format!("user:{user_id}"),
            "elevate_start",
            Some(&format!(r#"{{"user_id":{user_id}}}"#)),
        )
        .await;
    let flags = {
        let cfg = state.config.read().await;
        session_cookie_flags(cfg.integrations.effective_public_origin())
    };
    let max_age = ELEVATION_TTL.as_secs();
    let cookie = format!("{SESSION_COOKIE}={session_id}; {flags}; Max-Age={max_age}");
    Ok((
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(Elevated {
            ok: true,
            elevated: true,
            expires_in_secs: max_age,
        }),
    )
        .into_response())
}

/// Mint a portal session cookie for a first-party User.
///
/// # Errors
///
/// Returns the HTTP status the route answers with when the caller is not allowed, the request is malformed or the store fails.
#[doc(hidden)]
pub async fn issue_portal_session(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    user: &bookclerk_library::UserRecord,
    headers: &HeaderMap,
    audit_action: &str,
) -> Result<Response, StatusCode> {
    let identity = library
        .ensure_local_portal_identity(user.id, user.display_name.as_deref())
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    // A successful sign-in shows the patron still has the account, so it
    // cancels a recovery someone started for it, before the session is
    // issued: a sign-in that cannot cancel it fails.
    crate::recovery::cancel_on_sign_in(library, user.id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let session_raw = Uuid::new_v4().to_string();
    let ttl_hours = {
        let cfg = state.config.read().await;
        cfg.integrations.portal_session_ttl_hours.max(1)
    };
    let expires = Utc::now() + ChronoDuration::hours(ttl_hours as i64);
    let client = session_client_from_headers(headers);
    library
        .insert_portal_session_with_client(
            &hash_token(&session_raw),
            identity.id,
            expires,
            Some(&client),
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let _ = library
        .insert_security_audit_event(&format!("user:{}", user.id), audit_action, None)
        .await;
    let flags = {
        let cfg = state.config.read().await;
        session_cookie_flags(cfg.integrations.effective_public_origin())
    };
    let max_age = ttl_hours.saturating_mul(3600);
    let cookie = format!("{PORTAL_SESSION_COOKIE}={session_raw}; {flags}; Max-Age={max_age}");
    Ok((
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(PortalSessionIssued {
            ok: true,
            role: user.role.as_str().to_owned(),
        }),
    )
        .into_response())
}

/// End elevation by revoking the elevated operator session cookie.
#[utoipa::path(
    delete,
    path = "/api/auth/elevate",
    security(("operatorSession" = [])),
    responses(
        (status = 200, description = "Elevation ended.", body = OkResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session is impersonating a user."),
        (status = 400, description = "The session is not an elevated one."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn elevate_end(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let Some(op) = resolve_operator_session(&state, &auth, &headers).await? else {
        return Err(StatusCode::UNAUTHORIZED.into());
    };
    if op.elevated_from_user_id.is_none() {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let library = state.library_snapshot().await;
    let _ = library.delete_operator_session(&op.token_hash).await;
    let actor = op
        .elevated_from_user_id
        .map(|id| format!("user:{id}"))
        .unwrap_or_else(|| String::from("operator"));
    let _ = library
        .insert_security_audit_event(&actor, "elevate_end", None)
        .await;
    let flags = {
        let cfg = state.config.read().await;
        session_cookie_flags(cfg.integrations.effective_public_origin())
    };
    Ok((
        StatusCode::OK,
        [(
            header::SET_COOKIE,
            format!("{SESSION_COOKIE}=; {flags}; Max-Age=0"),
        )],
        Json(OkResponse::OK),
    )
        .into_response())
}

/// Operator (or elevated) session starts impersonating a User.
#[utoipa::path(
    post,
    path = "/api/auth/impersonate",
    request_body = ImpersonateRequest,
    responses(
        (status = 200, description = "The session now acts as the user. The portal session cookie is set to one of theirs, which ends no later than the operator session, and the one the request carried no longer works: an elevated Owner's own is set aside until impersonation stops, any other has ended.", body = ImpersonationStarted),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session is already impersonating a user, or the target user is disabled."),
        (status = 404, description = "No such user."),
        (status = 400, description = "Operator auth is off."),
        (status = 500, description = "The user could not be read, or the session could not be stored."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn impersonate(
    State(state): State<Arc<AppState>>,
    window: Option<Extension<WindowRequest>>,
    headers: HeaderMap,
    Json(body): Json<ImpersonateRequest>,
) -> Result<Response, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    if !auth.enabled {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let library = state.library_snapshot().await;
    // The elevated Owner whose own session the portal cookie may be.
    let mut own_session_of = None;
    let (token_hash, set_cookie, op_expires) =
        if let Some(op) = resolve_operator_session(&state, &auth, &headers).await? {
            own_session_of = op.elevated_from_user_id;
            (op.token_hash, None, op.expires_at)
        } else if authorize_operator_bearer_only(&auth, &headers) {
            // Mint a durable session so impersonation state can be stored.
            let session_id = Uuid::new_v4().to_string();
            let token_hash = hash_token(&session_id);
            let expires = Utc::now()
                + ChronoDuration::from_std(auth.session_ttl)
                    .unwrap_or_else(|_| ChronoDuration::hours(12));
            let client = session_client_from_headers(&headers);
            library
                .insert_operator_session_with_client(&token_hash, expires, Some(&client))
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            let flags = {
                let cfg = state.config.read().await;
                session_cookie_flags(cfg.integrations.effective_public_origin())
            };
            let max_age = auth.session_ttl.as_secs();
            let cookie = format!("{SESSION_COOKIE}={session_id}; {flags}; Max-Age={max_age}");
            (token_hash, Some(cookie), expires)
        } else {
            return Err(StatusCode::UNAUTHORIZED.into());
        };
    let target = library
        .get_user(body.user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    if matches!(target.status, UserStatus::Disabled) {
        return Err(StatusCode::FORBIDDEN.into());
    }
    // Before the session impersonates, so an impersonated user always has an
    // identity to act with.
    let identity = library
        .ensure_local_portal_identity(target.id, target.display_name.as_deref())
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    library
        .set_operator_session_impersonating(&token_hash, Some(target.id))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    // Mint a portal session cookie so `/api/portal/*` (Accounts linking) works
    // as the impersonated user without teaching portal routes about operator cookies.
    let mut set_cookies: Vec<HeaderValue> = Vec::new();
    if let Some(cookie) = set_cookie {
        if let Ok(v) = HeaderValue::from_str(&cookie) {
            set_cookies.push(v);
        }
    }
    // It ends with the operator session, so running out of operator access
    // never leaves the browser signed in as the user.
    {
        let cfg = state.config.read().await;
        // A lifetime too long to represent leaves the operator session's end.
        let expires = i64::try_from(cfg.integrations.portal_session_ttl_hours)
            .ok()
            .and_then(ChronoDuration::try_hours)
            .and_then(|ttl| Utc::now().checked_add_signed(ttl))
            .map_or(op_expires, |usual| usual.min(op_expires));
        let session_raw = session_for_identity_until(&library, &identity, expires, None)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let flags = session_cookie_flags(cfg.integrations.effective_public_origin());
        let max_age = seconds_until(expires);
        let portal_cookie =
            format!("{PORTAL_SESSION_COOKIE}={session_raw}; {flags}; Max-Age={max_age}");
        if let Ok(v) = HeaderValue::from_str(&portal_cookie) {
            set_cookies.push(v);
        }
    }
    // The cookie above replaces the caller's own, so nothing could sign out
    // of the session it named any more: end it now. An elevated Owner has not
    // signed out, so theirs is set aside until impersonation stops.
    // The desktop window keeps the patron's own session sealed for its next
    // launch and ends it itself on sign-out.
    if window.is_none() {
        if let Some(raw) = cookie_value(&headers, PORTAL_SESSION_COOKIE) {
            let replaced = hash_token(&raw);
            let parked = match own_session_of {
                Some(owner) => {
                    library
                        .park_portal_session(&replaced, &token_hash, owner)
                        .await
                }
                None => Ok(false),
            };
            let ended = match parked {
                Ok(false) => library.delete_portal_session(&replaced).await,
                done => done,
            };
            if let Err(err) = ended {
                tracing::warn!(error = %err, "failed to end the session impersonation replaced");
            }
        }
    }
    let _ = library
        .insert_security_audit_event(
            "operator",
            "impersonate_start",
            Some(&format!(r#"{{"user_id":{}}}"#, target.id)),
        )
        .await;
    let body = Json(ImpersonationStarted {
        ok: true,
        impersonating: AuthMeImpersonating {
            user_id: target.id,
            display_name: target.display_name,
            expires_in_secs: seconds_until(op_expires),
        },
    });
    let mut response = (StatusCode::OK, body).into_response();
    for cookie in set_cookies {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    Ok(response)
}

/// Clear impersonation on the current operator session.
#[utoipa::path(
    delete,
    path = "/api/auth/impersonate",
    security(("operatorSession" = [])),
    responses(
        (status = 200, description = "Impersonation ended. An elevated Owner's own portal session cookie is set again; otherwise the impersonation's portal cookie is cleared.", body = OkResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 500, description = "The session could not be updated."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn impersonate_end(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let Some(op) = resolve_operator_session(&state, &auth, &headers).await? else {
        return Err(StatusCode::UNAUTHORIZED.into());
    };
    if op.impersonating_user_id.is_none() {
        return Ok(Json(OkResponse::OK).into_response());
    }
    let library = state.library_snapshot().await;
    let prev = op.impersonating_user_id;
    library
        .set_operator_session_impersonating(&op.token_hash, None)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    // Drop the portal session minted for impersonation (best-effort).
    if let Some(raw) = cookie_value(&headers, PORTAL_SESSION_COOKIE) {
        let _ = library.delete_portal_session(&hash_token(&raw)).await;
    }
    let actor = op
        .elevated_from_user_id
        .map(|id| format!("user:{id}"))
        .unwrap_or_else(|| String::from("operator"));
    let detail = prev.map(|id| format!(r#"{{"user_id":{id}}}"#));
    let _ = library
        .insert_security_audit_event(&actor, "impersonate_end", detail.as_deref())
        .await;
    // An Owner who elevated gets their own portal session back, replacing
    // the one impersonation swapped in, so ending elevation later leaves
    // them signed in as themselves rather than with no session at all.
    let restored = match op.elevated_from_user_id {
        Some(user_id) => own_portal_cookie(&state, &library, user_id, &op.token_hash).await,
        None => None,
    };
    let cookie = match restored {
        Some(cookie) => cookie,
        None => {
            let cfg = state.config.read().await;
            let flags = session_cookie_flags(cfg.integrations.effective_public_origin());
            format!("{PORTAL_SESSION_COOKIE}=; {flags}; Max-Age=0")
        }
    };
    Ok((
        StatusCode::OK,
        [(header::SET_COOKIE, cookie)],
        Json(OkResponse::OK),
    )
        .into_response())
}

/// The portal session cookie that signs an elevated Owner back in as
/// themselves: the session impersonation set aside, under a new token, or
/// else a fresh one.
///
/// # Arguments
///
/// * `state` - Daemon state, for the session settings.
/// * `library` - The library the user lives in.
/// * `user_id` - The Owner to sign back in.
/// * `operator_hash` - Hash of their operator session's token.
///
/// # Returns
///
/// The `Set-Cookie` value, or `None` when the user is gone, disabled, or the
/// session cannot be made.
async fn own_portal_cookie(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    user_id: i64,
    operator_hash: &str,
) -> Option<String> {
    let user = library.get_user(user_id).await.ok()??;
    if matches!(user.status, UserStatus::Disabled) {
        return None;
    }
    let cfg = state.config.read().await;
    let own = Uuid::new_v4().to_string();
    let session_raw = match library
        .resume_portal_session(operator_hash, &hash_token(&own))
        .await
    {
        Ok(true) => own,
        Ok(false) => {
            let identity = library
                .ensure_local_portal_identity(user.id, user.display_name.as_deref())
                .await
                .ok()?;
            session_for_identity(library, &cfg.integrations, &identity)
                .await
                .ok()?
        }
        Err(err) => {
            tracing::warn!(error = %err, "the session impersonation set aside was not opened");
            return None;
        }
    };
    let flags = session_cookie_flags(cfg.integrations.effective_public_origin());
    let max_age = cfg.integrations.portal_session_ttl_hours * 3600;
    Some(format!(
        "{PORTAL_SESSION_COOKIE}={session_raw}; {flags}; Max-Age={max_age}"
    ))
}

/// Unfinished listens older than this are omitted from `GET /api/users`.
const USER_LIST_LISTENING_WITHIN: ChronoDuration = ChronoDuration::minutes(30);

/// List first-party users (operator or administrator provisioner).
///
/// Includes presence extras: non-expired portal sessions (`online` /
/// `last_active_at`), durable `last_seen_at` (survives logout), unfinished
/// listening within the last 30 minutes, and linked storefront accounts.
#[utoipa::path(
    get,
    path = "/api/users",
    security(("operatorToken" = []), ("operatorSession" = []), ("portalSession" = [])),
    responses(
        (status = 200, description = "The library's users.", body = UserListResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller may not do this."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn list_users(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<UserListResponse>, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    authorize_provisioner(&state, &auth, &headers, &library).await?;
    let files_dir = crate::profile::files_dir(&state).await;
    let users = library
        .list_users()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let extras = library
        .list_user_presence_extras(USER_LIST_LISTENING_WITHIN)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let default_controls = bookclerk_control_plane::default_member_controls(&library)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let email_problems = library
        .account_address_problems(&users)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let mut rows = Vec::new();
    for u in users {
        let identities = library
            .list_portal_identities_for_user(u.id)
            .await
            .unwrap_or_default();
        let sso_pictures = library
            .list_user_sso_pictures(u.id)
            .await
            .unwrap_or_default();
        let extra = extras.get(&u.id);
        let overrides = bookclerk_control_plane::member_control_overrides(&library, u.id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let controls = bookclerk_control_plane::effective_controls(&u, default_controls, overrides);
        rows.push(UserListEntry {
            summary: UserSummary::from_record(&u),
            email_problem: email_problems
                .get(&u.id)
                .map(|report| report.kind.wire_name().to_string()),
            online: extra.map(|e| e.online).unwrap_or(false),
            last_active_at: extra.and_then(|e| e.last_active_at).map(|t| t.to_rfc3339()),
            last_seen_at: u.last_seen_at.map(|t| t.to_rfc3339()),
            has_avatar: files_dir
                .as_ref()
                .is_some_and(|d| crate::profile::avatar_exists(d, u.id)),
            avatar_source: crate::profile::avatar_source_wire(u.avatar_source.as_deref()),
            gravatar_hash: crate::profile::gravatar_hash_for(u.email.as_deref()),
            sso_pictures: sso_pictures
                .iter()
                .map(|picture| UserSsoPictureSummary::from_record(picture, &state.covers))
                .collect(),
            listening: extra.and_then(|e| e.listening.clone()),
            integrations: extra.map(|e| e.integrations.clone()).unwrap_or_default(),
            controls,
            identities: identities
                .iter()
                .map(|p| UserIdentitySummary {
                    provider: p.provider.clone(),
                    external_user_id: p.external_user_id.clone(),
                    label: p.label.clone(),
                })
                .collect(),
        });
    }
    Ok(Json(UserListResponse { users: rows }))
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// Partial profile, role, or status patch for a first-party user.
pub struct PatchUserRequest {
    #[serde(default)]
    /// Replacement role (`owner` / `administrator` / `member`) when present.
    #[schema(example = "administrator")]
    pub role: Option<String>,
    #[serde(default)]
    /// Replacement status (`active` / `disabled`) when present.
    #[schema(example = "active")]
    pub status: Option<String>,
    #[serde(default)]
    /// Replacement display name when present.
    #[schema(example = "Sam Reader")]
    pub display_name: Option<String>,
    #[serde(default)]
    /// Replacement local login name when present.
    #[schema(example = "sam")]
    pub login_name: Option<String>,
    #[serde(default)]
    /// Replacement email when present.
    #[schema(example = "sam@example.com")]
    pub email: Option<String>,
}

/// 409 body when the patch would remove the last administrator.
fn last_administrator_response() -> Response {
    (
        StatusCode::CONFLICT,
        Json(UserChangeConflict {
            error: "last_administrator",
        }),
    )
        .into_response()
}

/// 409 body when the patch would remove the last owner.
fn last_owner_response() -> Response {
    (
        StatusCode::CONFLICT,
        Json(UserChangeConflict {
            error: "last_owner",
        }),
    )
        .into_response()
}

/// Patch role/status/display/login/email for a first-party user
/// (provisioner).
#[utoipa::path(
    patch,
    path = "/api/users/{id}",
    params(("id" = i64, Path, description = "User id.")),
    request_body = PatchUserRequest,
    security(("operatorToken" = []), ("operatorSession" = []), ("portalSession" = [])),
    responses(
        (status = 200, description = "The user after the change.", body = UserChangeResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller may not do this."),
        (status = 400, description = "A value is invalid. An invalid email names itself; any other invalid value gets the standard error body.", body = UserChangeInvalid, example = json!({"error": "invalid_email", "message": "Enter a valid email address."})),
        (status = 404, description = "No such user."),
        (status = 409, description = "The change would leave the library without an owner or administrator (`error` names which), or the login name or email is taken by another user (the standard error body).", body = UserChangeConflict, example = json!({"error": "last_owner"})),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn patch_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Path(user_id): axum::extract::Path<i64>,
    Json(body): Json<PatchUserRequest>,
) -> Result<Response, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    let actor = authorize_provisioner(&state, &auth, &headers, &library).await?;
    if body.role.is_none()
        && body.status.is_none()
        && body.display_name.is_none()
        && body.login_name.is_none()
        && body.email.is_none()
    {
        return Err(StatusCode::BAD_REQUEST.into());
    }

    let mut user = library
        .get_user(user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let is_self = actor.user_id() == Some(user_id);
    if !actor.can_manage_target(user.role, is_self) {
        return Err(StatusCode::FORBIDDEN.into());
    }
    if !is_self {
        require_admin_control(&library, actor, AdminControl::ManageMembers).await?;
    }
    if let Some(role_raw) = body.role.as_deref() {
        let Some(role) = UserRole::parse(role_raw.trim()) else {
            return Err(StatusCode::BAD_REQUEST.into());
        };
        if !actor.can_assign_role(role) {
            return Err(StatusCode::FORBIDDEN.into());
        }
        user = match library.set_user_role(user_id, role).await {
            Ok(u) => u,
            Err(LibraryError::LastOwner) => return Ok(last_owner_response()),
            Err(LibraryError::LastAdministrator) => return Ok(last_administrator_response()),
            Err(LibraryError::NotFound(_)) => return Err(StatusCode::NOT_FOUND.into()),
            Err(_) => return Err(StatusCode::INTERNAL_SERVER_ERROR.into()),
        };
    }

    if let Some(status_raw) = body.status.as_deref() {
        let status = match status_raw.trim() {
            "active" => UserStatus::Active,
            "disabled" => UserStatus::Disabled,
            _ => return Err(StatusCode::BAD_REQUEST.into()),
        };
        user = match library.set_user_status(user_id, status).await {
            Ok(u) => u,
            Err(LibraryError::LastOwner) => return Ok(last_owner_response()),
            Err(LibraryError::LastAdministrator) => return Ok(last_administrator_response()),
            Err(LibraryError::NotFound(_)) => return Err(StatusCode::NOT_FOUND.into()),
            Err(_) => return Err(StatusCode::INTERNAL_SERVER_ERROR.into()),
        };
        if matches!(status, UserStatus::Disabled) {
            let _ = library.delete_portal_sessions_for_user(user_id).await;
        }
    }

    if let Some(display_name) = body.display_name.as_deref() {
        user = library
            .set_user_display_name(user_id, Some(display_name))
            .await
            .map_err(|_| StatusCode::NOT_FOUND)?;
    }

    if let Some(login_name) = body.login_name.as_deref() {
        user = library
            .set_user_login_name(user_id, Some(login_name))
            .await
            .map_err(|_| StatusCode::CONFLICT)?;
    }

    if let Some(email) = body.email.as_deref() {
        let before = user.email.clone();
        user = match library.set_user_email(user_id, Some(email)).await {
            Ok(u) => u,
            Err(LibraryError::InvalidEmail) => {
                return Ok((
                    StatusCode::BAD_REQUEST,
                    Json(UserChangeInvalid {
                        error: "invalid_email",
                        message: "Enter a valid email address.",
                    }),
                )
                    .into_response());
            }
            Err(_) => return Err(StatusCode::CONFLICT.into()),
        };
        // A new address is unverified until a link mailed to it is used.
        if let Some(address) = user
            .email
            .as_deref()
            .filter(|now| before.as_deref() != Some(*now))
        {
            crate::account_mail::queue_verification_if_ready(&state, user.id, address).await;
        }
    }

    let _ = library
        .insert_security_audit_event(
            &actor.audit_actor(),
            "user_patch",
            Some(&format!(
                r#"{{"user_id":{},"role":"{}","status":"{}"}}"#,
                user.id,
                user.role.as_str(),
                user.status.as_str()
            )),
        )
        .await;

    Ok(Json(UserChangeResponse {
        ok: true,
        user: UserSummary::from_record(&user),
    })
    .into_response())
}

/// Mint a fresh local claim ticket for an active first-party user.
#[utoipa::path(
    post,
    path = "/api/users/{id}/claim-ticket",
    params(("id" = i64, Path, description = "User id.")),
    security(("operatorToken" = []), ("operatorSession" = []), ("portalSession" = [])),
    responses(
        (status = 200, description = "A fresh claim ticket.", body = UserClaimTicketResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller may not do this."),
        (status = 404, description = "No such user."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn create_user_claim_ticket(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Path(user_id): axum::extract::Path<i64>,
) -> Result<Json<UserClaimTicketResponse>, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    let actor = authorize_provisioner(&state, &auth, &headers, &library).await?;
    let user = library
        .get_user(user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    if !actor.can_provision_target(user.role, user_id) {
        return Err(StatusCode::FORBIDDEN.into());
    }
    require_admin_control(&library, actor, AdminControl::ManageMembers).await?;
    if matches!(user.status, UserStatus::Disabled) {
        return Err(StatusCode::FORBIDDEN.into());
    }
    let actor_s = actor.audit_actor();
    let identity = library
        .ensure_local_portal_identity(user.id, user.display_name.as_deref())
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let claim = mint_local_claim(&library, identity.id, &actor_s).await?;
    let _ = library
        .insert_security_audit_event(
            &actor_s,
            "user_claim_ticket",
            Some(&format!(r#"{{"user_id":{user_id}}}"#)),
        )
        .await;
    let invite_url = invite_magic_link(&state, &headers, &claim);
    Ok(Json(UserClaimTicketResponse {
        ok: true,
        claim_ticket: claim,
        invite_url,
    }))
}

/// Mails a user a new invite through account mail. The invite's ticket is
/// minted when the mail is sent and voids the user's other unredeemed
/// tickets, so only the newest invite works.
#[utoipa::path(
    post,
    path = "/api/users/{id}/invite-email",
    params(("id" = i64, Path, description = "User id.")),
    security(("operatorToken" = []), ("operatorSession" = []), ("portalSession" = [])),
    responses(
        (status = 202, description = "The invite is queued.", body = crate::account_mail::AccountMailQueued),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller may not do this, or the user is disabled."),
        (status = 404, description = "No such user."),
        (status = 409, description = "The user has no email address, or account mail is not set up.", body = crate::http_error::ErrorMessage, example = json!({"error": "the user has no email address"})),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn post_user_invite_email(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Path(user_id): axum::extract::Path<i64>,
) -> Result<Response, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    let actor = authorize_provisioner(&state, &auth, &headers, &library).await?;
    let user = library
        .get_user(user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    if !actor.can_provision_target(user.role, user_id) {
        return Err(StatusCode::FORBIDDEN.into());
    }
    require_admin_control(&library, actor, AdminControl::ManageMembers).await?;
    if matches!(user.status, UserStatus::Disabled) {
        return Err(StatusCode::FORBIDDEN.into());
    }
    let queued = match crate::account_mail::queue_invite(
        &state,
        user_id,
        user.email.as_deref(),
        actor.user_id(),
    )
    .await
    {
        Ok(queued) => queued,
        Err(answer) => return Ok(Result::<Response, _>::Err(answer).into_response()),
    };
    let _ = library
        .insert_security_audit_event(
            &actor.audit_actor(),
            "user_invite_email",
            Some(&format!(r#"{{"user_id":{user_id}}}"#)),
        )
        .await;
    Ok((StatusCode::ACCEPTED, Json(queued)).into_response())
}

/// Invalidate a user's password, revoke sessions, and mint a claim ticket for reset.
#[utoipa::path(
    post,
    path = "/api/users/{id}/reset-password",
    params(("id" = i64, Path, description = "User id.")),
    security(("operatorToken" = []), ("operatorSession" = []), ("portalSession" = [])),
    responses(
        (status = 200, description = "The password was cleared; a claim ticket for the reset.", body = UserPasswordResetResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller may not do this."),
        (status = 404, description = "No such user."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn reset_user_password(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Path(user_id): axum::extract::Path<i64>,
) -> Result<Json<UserPasswordResetResponse>, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    let actor = authorize_provisioner(&state, &auth, &headers, &library).await?;
    let user = library
        .get_user(user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    if !actor.can_provision_target(user.role, user_id) {
        return Err(StatusCode::FORBIDDEN.into());
    }
    require_admin_control(&library, actor, AdminControl::ManageMembers).await?;
    if matches!(user.status, UserStatus::Disabled) {
        return Err(StatusCode::FORBIDDEN.into());
    }
    let actor_s = actor.audit_actor();
    library
        .set_user_password_hash(user_id, None)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    // The misses were against the password that is gone.
    auth.clear_recheck_lockout(user_id).await;
    let revoked = library
        .delete_portal_sessions_for_user(user_id)
        .await
        .unwrap_or(0);
    let identity = library
        .ensure_local_portal_identity(user.id, user.display_name.as_deref())
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let claim = mint_local_claim(&library, identity.id, &actor_s).await?;
    let _ = library
        .insert_security_audit_event(
            &actor_s,
            "user_password_reset",
            Some(&format!(
                r#"{{"user_id":{user_id},"revoked_sessions":{revoked}}}"#
            )),
        )
        .await;
    Ok(Json(UserPasswordResetResponse {
        ok: true,
        claim_ticket: claim,
        revoked_sessions: revoked,
    }))
}

/// Delete a user and their personal data (wishlist / links / sessions); keep acquired books.
///
/// Operators/administrators may delete any user. Portal callers may delete
/// only their own account (self-service).
#[utoipa::path(
    delete,
    path = "/api/users/{id}",
    params(("id" = i64, Path, description = "User id.")),
    security(("operatorToken" = []), ("operatorSession" = []), ("portalSession" = [])),
    responses(
        (status = 200, description = "The user and their personal data were deleted.", body = UserDeletedResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller may not do this."),
        (status = 404, description = "No such user."),
        (status = 409, description = "The user is the last Owner or Administrator."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn delete_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Path(user_id): axum::extract::Path<i64>,
) -> Result<Response, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    // A lookup that did not answer is not "self": an operator still goes
    // ahead, and a portal caller gets the session-check refusal from
    // `authorize_provisioner`.
    let portal_self_id = optional_portal_identity(&library, &headers)
        .await
        .ok()
        .flatten()
        .and_then(|identity| identity.user_id);
    let is_self = portal_self_id == Some(user_id);
    // Authorize before reading the target, so a caller whose sign-in could
    // not be checked gets the session-check refusal rather than a 404 or 500
    // from the target read, and a caller without rights learns nothing about
    // which users exist.
    let provisioner = match authorize_provisioner(&state, &auth, &headers, &library).await {
        Ok(actor) => Some(actor),
        Err(CallerRefusal::Status(StatusCode::FORBIDDEN | StatusCode::UNAUTHORIZED)) if is_self => {
            None
        }
        Err(other) => return Err(other),
    };
    let target = library
        .get_user(user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let actor = match provisioner {
        Some(actor) => {
            if !actor.can_manage_target(target.role, is_self) {
                return Err(StatusCode::FORBIDDEN.into());
            }
            if !is_self {
                require_admin_control(&library, actor, AdminControl::ManageMembers).await?;
            }
            actor.audit_actor()
        }
        None => format!("user:{user_id}"),
    };
    match library.delete_user(user_id).await {
        Ok(()) => {
            let _ = library
                .insert_security_audit_event(
                    &actor,
                    if is_self {
                        "user_self_delete"
                    } else {
                        "user_delete"
                    },
                    Some(&format!(r#"{{"user_id":{user_id}}}"#)),
                )
                .await;
            if let Some(dir) = crate::profile::files_dir(&state).await {
                crate::profile::remove_avatar(&dir, user_id);
            }
            let mut response =
                (StatusCode::OK, Json(UserDeletedResponse { ok: true })).into_response();
            if is_self {
                let flags = {
                    let cfg = state.config.read().await;
                    session_cookie_flags(cfg.integrations.effective_public_origin())
                };
                let clear = format!("{PORTAL_SESSION_COOKIE}=; {flags}; Max-Age=0");
                if let Ok(v) = HeaderValue::from_str(&clear) {
                    response.headers_mut().append(header::SET_COOKIE, v);
                }
            }
            Ok(response)
        }
        Err(LibraryError::NotFound(_)) => Err(StatusCode::NOT_FOUND.into()),
        Err(LibraryError::LastOwner) => Err(StatusCode::CONFLICT.into()),
        Err(LibraryError::LastAdministrator) => Err(StatusCode::CONFLICT.into()),
        Err(_) => Err(StatusCode::INTERNAL_SERVER_ERROR.into()),
    }
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// Operator-only body for creating the first Owner when none exist.
pub struct BootstrapRequest {
    #[serde(default)]
    /// Optional display name; falls back to login or email.
    #[schema(example = "Dana Reader")]
    pub display_name: Option<String>,
    #[serde(default)]
    /// Optional local login name.
    #[schema(example = "dana")]
    pub login_name: Option<String>,
    #[serde(default)]
    /// Optional email.
    #[schema(example = "dana@example.com")]
    pub email: Option<String>,
    #[serde(default)]
    /// Optional password (at least 8 characters), used exactly as sent; hashed before persist and never stored in plaintext.
    #[schema(example = "correct horse battery staple")]
    pub password: Option<String>,
}

/// Operator-only bootstrap of the first Owner when none exist.
#[utoipa::path(
    post,
    path = "/api/auth/bootstrap",
    request_body = BootstrapRequest,
    security(("operatorToken" = []), ("operatorSession" = [])),
    responses(
        (status = 200, description = "The first Owner was created.", body = OwnerBootstrapped),
        (status = 401, description = "The caller is not the operator."),
        (status = 409, description = "An Owner or Administrator already exists."),
        (status = 400, description = "The email is invalid, or the password is blank, shorter than 8 characters or longer than 1024 bytes."),
        (status = 500, description = "The library could not be read or written."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn bootstrap(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<BootstrapRequest>,
) -> Result<Json<OwnerBootstrapped>, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    if auth.enabled && !authorize_operator(&state, &auth, &headers).await? {
        return Err(StatusCode::UNAUTHORIZED.into());
    }
    let library = state.library_snapshot().await;
    let owners = library
        .count_owners()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let admins = library
        .count_administrators()
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    // First bootstrap when no owners (and no legacy administrators) exist.
    if owners > 0 || admins > 0 {
        return Err(StatusCode::CONFLICT.into());
    }
    let password_hash = optional_password_hash(body.password.as_deref()).await?;
    let login = body
        .login_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let email = body
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let display = body
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(login)
        .or(email);
    let user = match library
        .create_user_with_profile(
            UserRole::Owner,
            display,
            login,
            email,
            password_hash.as_deref(),
        )
        .await
    {
        Ok(user) => user,
        Err(LibraryError::InvalidEmail) => return Err(StatusCode::BAD_REQUEST.into()),
        Err(_) => return Err(StatusCode::INTERNAL_SERVER_ERROR.into()),
    };
    let identity = library
        .ensure_local_portal_identity(user.id, display)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let claim = mint_local_claim(&library, identity.id, "bootstrap").await?;
    let _ = library
        .insert_security_audit_event(
            "operator",
            "bootstrap_owner",
            Some(&format!(r#"{{"user_id":{}}}"#, user.id)),
        )
        .await;
    let invite_url = invite_magic_link(&state, &headers, &claim);
    Ok(Json(OwnerBootstrapped {
        ok: true,
        user_id: user.id,
        claim_ticket: claim,
        invite_url,
        login_name: user.login_name,
        has_password: password_hash.is_some(),
    }))
}

/// Hashes the password a new user is created with, if one was given.
///
/// # Returns
///
/// The hash, or `None` when the field is omitted or empty.
///
/// # Errors
///
/// 400 when the password breaks [`bookclerk_library::check_new_password`], and 500 when it
/// cannot be hashed.
async fn optional_password_hash(password: Option<&str>) -> Result<Option<String>, StatusCode> {
    let Some(password) = password.filter(|password| !password.is_empty()) else {
        return Ok(None);
    };
    bookclerk_library::check_new_password(password).map_err(|_| StatusCode::BAD_REQUEST)?;
    hash_new_password(password)
        .await
        .map(Some)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// Provisioner body for creating a user and optional invite ticket.
pub struct CreateUserRequest {
    #[serde(default)]
    /// Role to assign when permitted (`member` when omitted).
    #[schema(example = "member")]
    pub role: Option<String>,
    #[serde(default)]
    /// Optional display name for the new user.
    #[schema(example = "Sam Reader")]
    pub display_name: Option<String>,
    #[serde(default)]
    /// Optional local login name for the new user.
    #[schema(example = "sam")]
    pub login_name: Option<String>,
    #[serde(default)]
    /// Optional email for the new user.
    #[schema(example = "sam@example.com")]
    pub email: Option<String>,
    #[serde(default)]
    /// Optional password (at least 8 characters), used exactly as sent; hashed before persist. Empty or omitted leaves the user passwordless.
    #[schema(example = "correct horse battery staple")]
    pub password: Option<String>,
    /// When true (default), also invite the user: by mail when account mail
    /// is ready and an email is given, otherwise as a claim ticket and link
    /// in the answer.
    #[serde(default = "default_true")]
    #[schema(example = true)]
    pub mint_invite: bool,
}

/// Serde default so `mint_invite` is true when the field is omitted.
fn default_true() -> bool {
    true
}

/// Owner/admin or operator creates a user and optional invite magic link.
#[utoipa::path(
    post,
    path = "/api/users",
    request_body = CreateUserRequest,
    security(("operatorToken" = []), ("operatorSession" = []), ("portalSession" = [])),
    responses(
        (status = 200, description = "The new user, with an invite link when one was asked for.", body = UserCreatedResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller may not do this."),
        (status = 400, description = "The request is invalid, such as a password that is blank, shorter than 8 characters or longer than 1024 bytes."),
        (status = 409, description = "The login is taken."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn create_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<CreateUserRequest>,
) -> Result<Json<UserCreatedResponse>, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    let actor = authorize_provisioner(&state, &auth, &headers, &library).await?;
    let Some(role) = UserRole::parse(body.role.as_deref().unwrap_or("member")) else {
        return Err(StatusCode::BAD_REQUEST.into());
    };
    if !actor.can_assign_role(role) {
        return Err(StatusCode::FORBIDDEN.into());
    }
    require_admin_control(&library, actor, AdminControl::ManageMembers).await?;
    let actor_s = actor.audit_actor();
    let password_hash = optional_password_hash(body.password.as_deref()).await?;
    let login = body
        .login_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let email = body
        .email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let display = body
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(login)
        .or(email);
    let user = match library
        .create_user_with_profile(role, display, login, email, password_hash.as_deref())
        .await
    {
        Ok(user) => user,
        Err(LibraryError::InvalidEmail) => return Err(StatusCode::BAD_REQUEST.into()),
        Err(_) => return Err(StatusCode::CONFLICT.into()),
    };
    let identity = library
        .ensure_local_portal_identity(user.id, display)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    // With account mail ready, the invite goes to the user's address and
    // its ticket is minted when it is sent, so no link is handed back.
    let invite_emailed = match (body.mint_invite, user.email.as_deref()) {
        (true, Some(address)) => {
            crate::account_mail::queue_invite_if_ready(&state, user.id, address, actor.user_id())
                .await
        }
        _ => false,
    };
    let claim = if body.mint_invite && !invite_emailed {
        Some(mint_local_claim(&library, identity.id, &actor_s).await?)
    } else {
        None
    };
    let invite_url = claim
        .as_deref()
        .map(|ticket| invite_magic_link(&state, &headers, ticket));
    let _ = library
        .insert_security_audit_event(
            &actor_s,
            "provision_user",
            Some(&format!(
                r#"{{"user_id":{},"role":"{}"}}"#,
                user.id,
                role.as_str()
            )),
        )
        .await;
    Ok(Json(UserCreatedResponse {
        ok: true,
        user: UserSummary::from_record(&user),
        claim_ticket: claim,
        invite_url,
        invite_emailed,
    }))
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// JSON body for local password login (login name or email plus password).
pub struct PasswordLoginRequest {
    /// Login name or email.
    #[schema(example = "dana")]
    pub login: String,
    /// Password verified against the stored hash; mismatch fails closed and counts toward lockout.
    #[schema(example = "correct horse battery staple")]
    pub password: String,
}

/// Local password login → portal session cookie, or a TOTP challenge when enabled.
#[utoipa::path(
    post,
    path = "/api/auth/password",
    request_body = PasswordLoginRequest,
    responses(
        (status = 200, description = "Signed in (portal session cookie), or a TOTP challenge.", body = PasswordLoginOutcome),
        (status = 401, description = "The login or password is wrong, or the user has no password (`invalid_credentials`).", body = crate::http_error::ErrorJson, example = json!({"error": "invalid_credentials", "message": "Invalid login or password.", "status": 401})),
        (status = 429, description = "Too many failed attempts from this client or for this account; retry after `Retry-After` seconds.", body = LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
        (status = 403, description = "The account is disabled (`account_disabled`), or the server requires a second factor and the user has a passkey but no authenticator app (`passkey_required`).", body = crate::http_error::ErrorJson, examples(
            ("account_disabled" = (summary = "The account is disabled.", value = json!({"error": "account_disabled", "message": "This account is disabled.", "status": 403}))),
            ("passkey_required" = (summary = "The server requires a passkey.", value = json!({"error": "passkey_required", "message": "This server requires a passkey or authenticator app. Sign in with a passkey.", "status": 403}))),
        )),
        (status = 500, description = "The user or password hash could not be read, the attempt could not be counted, or the session could not be stored."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn password_login(
    State(state): State<Arc<AppState>>,
    ClientIp(client_key): ClientIp,
    headers: HeaderMap,
    Json(body): Json<PasswordLoginRequest>,
) -> Result<Response, StatusCode> {
    let auth = state.auth_snapshot().await;
    // Counted before anything is checked, so a burst is held to the cap.
    let attempt = match auth.begin_login_attempt(&client_key).await {
        Ok(attempt) => attempt,
        Err(retry_after) => {
            return Ok(too_many_requests(retry_after));
        }
    };
    let library = state.library_snapshot().await;
    match password_login_counted(&state, &auth, &library, &client_key, &headers, &body).await {
        Ok(PasswordLoginResult::Refused(res)) => Ok(res),
        // Only this attempt is taken back: a right password says nothing
        // about the client's misses against other accounts.
        Ok(PasswordLoginResult::PasswordRight(res)) => {
            auth.withdraw_login_attempt(&attempt).await;
            Ok(res)
        }
        // A fault is not a wrong password.
        Err(status) => {
            auth.withdraw_login_attempt(&attempt).await;
            Err(status)
        }
    }
}

/// How a password sign-in ended, for the client's failure count.
enum PasswordLoginResult {
    /// The login or password was wrong, or the account is locked.
    Refused(Response),
    /// The password was right: a session, a challenge, or word that the
    /// account cannot sign in this way.
    PasswordRight(Response),
}

/// [`password_login`] once the attempt is counted for the client.
///
/// Every refusal before the password is known to be right looks the same
/// and does the same hash work, whether the account exists, is disabled or
/// has no password.
///
/// # Errors
///
/// Returns 500 when the library or the stored hash cannot be read or the
/// session cannot be stored; the attempt does not count for the account.
async fn password_login_counted(
    state: &AppState,
    auth: &OperatorAuthState,
    library: &bookclerk_library::LibraryStore,
    client_key: &str,
    headers: &HeaderMap,
    body: &PasswordLoginRequest,
) -> Result<PasswordLoginResult, StatusCode> {
    let failed = |_| StatusCode::INTERNAL_SERVER_ERROR;
    let mut user = library
        .get_user_by_login_name(&body.login)
        .await
        .map_err(failed)?;
    let mut step = SignInStep::Password;
    if user.is_none() {
        step = SignInStep::PasswordByEmail;
        user = library
            .get_user_by_email(&body.login)
            .await
            .map_err(failed)?;
    }
    let account = match &user {
        Some(user) => SignInAccount::User(user.id),
        None => SignInAccount::Unknown(&body.login),
    };
    let attempt = match auth
        .begin_account_attempt(library, account, step, client_key)
        .await
    {
        Ok(attempt) => attempt,
        Err(AccountRefusal::Locked(retry_after)) => {
            return Ok(PasswordLoginResult::Refused(too_many_requests(retry_after)))
        }
        Err(AccountRefusal::Unavailable) => return Err(StatusCode::INTERNAL_SERVER_ERROR),
    };
    let checked = async {
        let hash = match &user {
            Some(user) => library.get_user_password_hash(user.id).await?,
            None => None,
        };
        check_password(&body.password, hash.as_deref()).await
    };
    let right = match checked.await {
        Ok(right) => right,
        Err(_) => {
            auth.withdraw_account_attempt(library, &attempt).await;
            return Err(StatusCode::INTERNAL_SERVER_ERROR);
        }
    };
    let Some(user) = user.filter(|_| right) else {
        audit_account_lockout(library, account, step, &attempt).await;
        return Ok(PasswordLoginResult::Refused(invalid_login_or_password()));
    };
    auth.account_attempt_succeeded(library, &attempt).await;
    if matches!(user.status, UserStatus::Disabled) {
        return Ok(PasswordLoginResult::PasswordRight(json_auth_error(
            StatusCode::FORBIDDEN,
            "account_disabled",
            "This account is disabled.",
        )));
    }
    let require_second_factor = crate::totp::require_second_factor(state).await;
    if let Some(early) =
        crate::totp::after_password_verified(library, &user, require_second_factor).await?
    {
        return Ok(PasswordLoginResult::PasswordRight(early));
    }
    let res = issue_portal_session(state, library, &user, headers, "password_login").await?;
    auth.remember_sign_in_client(library, account, client_key)
        .await;
    Ok(PasswordLoginResult::PasswordRight(res))
}

/// Records in the security audit log that a miss locked an account's
/// sign-in; does nothing for a miss below the cap or a name nobody has.
///
/// # Arguments
///
/// * `library` - The library whose log is written.
/// * `account` - The account the miss was against.
/// * `step` - The step of signing in it was for.
/// * `attempt` - The counted miss.
pub(crate) async fn audit_account_lockout(
    library: &bookclerk_library::LibraryStore,
    account: SignInAccount<'_>,
    step: SignInStep,
    attempt: &AccountAttempt,
) {
    let (SignInAccount::User(user_id), Some(lockout)) = (account, attempt.lockout()) else {
        return;
    };
    let detail = serde_json::json!({
        "user_id": user_id,
        "step": step.as_str(),
        "locked_secs": lockout.as_secs(),
    });
    let _ = library
        .insert_security_audit_event(
            &format!("user:{user_id}"),
            "sign_in_locked",
            Some(&detail.to_string()),
        )
        .await;
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// JSON body for setting a password (self or provisioner target).
pub struct SetPasswordRequest {
    /// New password, used exactly as sent: at least 8 characters and at most 1024 bytes, not blank. Hashed before persist.
    #[schema(example = "new horse battery staple")]
    pub password: String,
    /// Required when the caller already has a password (not first-time invite setup).
    #[serde(default)]
    #[schema(example = "correct horse battery staple")]
    pub current_password: Option<String>,
    #[serde(default)]
    /// Target `users.id` when a provisioner sets another user's password.
    #[schema(example = 7)]
    pub user_id: Option<i64>,
}

/// Set password for self (portal) or target user (operator/admin); revokes sessions.
#[utoipa::path(
    put,
    path = "/api/auth/password",
    request_body = SetPasswordRequest,
    security(("operatorToken" = []), ("operatorSession" = []), ("portalSession" = [])),
    responses(
        (status = 200, description = "The password was set and other sessions revoked.", body = PasswordSet),
        (status = 401, description = "The caller is not signed in; or they already have a password and `current_password` is missing or wrong; or they set a first password from a session older than 15 minutes, and must sign in again."),
        (status = 429, description = "Too many wrong `current_password` attempts for this account; try again after the lockout."),
        (status = 403, description = "The caller may not set that user's password: not a provisioner, or a role the caller cannot manage."),
        (status = 400, description = "The password is blank, shorter than 8 characters or longer than 1024 bytes (the standard error body)."),
        (status = 404, description = "No such user."),
        (status = 500, description = "The password could not be hashed, or the library could not be read or written."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn set_password(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<SetPasswordRequest>,
) -> Result<Json<PasswordSet>, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    let password = body.password.as_str();
    bookclerk_library::check_new_password(password).map_err(|_| StatusCode::BAD_REQUEST)?;
    // An operator naming `user_id` goes ahead when the portal lookup did
    // not answer (`authorize_provisioner` refuses a portal caller then);
    // self-service needs the lookup.
    let portal = optional_portal_identity(&library, &headers).await;
    let portal_uid = portal
        .as_ref()
        .ok()
        .and_then(|identity| identity.as_ref())
        .and_then(|identity| identity.user_id);
    let (target_id, actor_s, self_service) = if let Some(uid) = body.user_id {
        if portal_uid == Some(uid) {
            (uid, format!("user:{uid}"), true)
        } else {
            let actor = authorize_provisioner(&state, &auth, &headers, &library).await?;
            let target = library
                .get_user(uid)
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
                .ok_or(StatusCode::NOT_FOUND)?;
            if !actor.can_provision_target(target.role, uid) {
                return Err(StatusCode::FORBIDDEN.into());
            }
            require_admin_control(&library, actor, AdminControl::ManageMembers).await?;
            (uid, actor.audit_actor(), false)
        }
    } else if let Some(uid) = portal_uid {
        (uid, format!("user:{uid}"), true)
    } else {
        return Err(match portal {
            Err(refusal) => refusal,
            Ok(_) => StatusCode::UNAUTHORIZED.into(),
        });
    };
    if self_service {
        let existing_hash = library
            .get_user_password_hash(target_id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if let Some(hash) = existing_hash {
            let current = body
                .current_password
                .as_deref()
                .filter(|s| !s.is_empty())
                .ok_or(StatusCode::UNAUTHORIZED)?;
            recheck_account_password(&auth, target_id, current, &hash)
                .await?
                .into_gate_result()?;
        } else {
            // A first password is a new way in that outlives this session,
            // so an old session, which may be a stolen one, cannot add it.
            require_recent_portal_reauth(&state, &headers, target_id, None).await?;
        }
    }
    let hash = hash_new_password(password)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    library
        .set_user_password_hash(target_id, Some(&hash))
        .await
        .map_err(|err| match err {
            LibraryError::NotFound(_) => StatusCode::NOT_FOUND,
            LibraryError::Schema(_)
            | LibraryError::Orm(_)
            | LibraryError::Config(_)
            | LibraryError::Io(_)
            | LibraryError::LastAdministrator
            | LibraryError::LastOwner
            | LibraryError::InvalidEmail
            | LibraryError::Unavailable(_)
            | LibraryError::Conflict(_)
            | LibraryError::Forbidden(_)
            | LibraryError::Invalid(_)
            | LibraryError::OutcomeUnknown { .. }
            | LibraryError::Other(_) => StatusCode::INTERNAL_SERVER_ERROR,
            LibraryError::LimitExceeded(_) => StatusCode::UNPROCESSABLE_ENTITY,
        })?;
    // A new password (including a provisioner's reset) lifts the account lockout.
    auth.clear_recheck_lockout(target_id).await;
    let revoked = library
        .delete_portal_sessions_for_user(target_id)
        .await
        .unwrap_or(0);
    let _ = library
        .insert_security_audit_event(
            &actor_s,
            "password_change",
            Some(&format!(r#"{{"revoked_sessions":{revoked}}}"#)),
        )
        .await;
    Ok(Json(PasswordSet {
        ok: true,
        revoked_sessions: revoked,
    }))
}

/// Issues a raw claim ticket and persists only its hash (7-day TTL).
async fn mint_local_claim(
    library: &bookclerk_library::LibraryStore,
    identity_id: i64,
    created_by: &str,
) -> Result<String, StatusCode> {
    let raw = Uuid::new_v4().to_string();
    let expires = Utc::now() + ChronoDuration::days(7);
    library
        .insert_claim_ticket(&hash_token(&raw), Some(identity_id), expires, created_by)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(raw)
}

/// Shareable magic-link invite URL (`/invite?ticket=…`).
fn invite_magic_link(state: &AppState, headers: &HeaderMap, ticket: &str) -> String {
    if let Ok(cfg) = state.config.try_read() {
        if let Some(url) = bookclerk_integrations::ticket_portal_url(&cfg.integrations, ticket) {
            return url;
        }
        let origin = crate::origin::effective_origin_from_config(&cfg, Some(headers));
        return format!("{origin}/invite?ticket={ticket}");
    }
    let origin = crate::origin::detected_origin(headers, &bookclerk_config::ListenAddrs::default());
    format!("{origin}/invite?ticket={ticket}")
}

/// A first-party user as the Users routes return one: profile, role and
/// status, never the password hash.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct UserSummary {
    /// Surrogate primary key assigned by the database.
    #[schema(example = 7)]
    pub id: i64,
    /// First-party role.
    #[schema(example = "member")]
    pub role: UserRole,
    /// Whether the account may sign in.
    #[schema(example = "active")]
    pub status: UserStatus,
    /// Human-readable name shown in the UI, when set.
    #[schema(example = "Sam Reader")]
    pub display_name: Option<String>,
    /// Local username for password login, when set.
    #[schema(example = "sam")]
    pub login_name: Option<String>,
    /// Contact email, when set.
    #[schema(example = "sam@example.com")]
    pub email: Option<String>,
    /// Whether a local password is stored for the user.
    #[schema(example = true)]
    pub has_password: bool,
    /// Whether the email address was proven by a link mailed to it.
    #[schema(example = false)]
    pub email_verified: bool,
}

impl UserSummary {
    /// Summarizes a stored user row.
    ///
    /// # Arguments
    ///
    /// * `user` - The row to summarize.
    fn from_record(user: &bookclerk_library::UserRecord) -> Self {
        Self {
            id: user.id,
            role: user.role,
            status: user.status,
            display_name: user.display_name.clone(),
            login_name: user.login_name.clone(),
            email: user.email.clone(),
            has_password: user.has_password,
            email_verified: user.email_verified,
        }
    }
}

/// An external sign-in identity linked to a user.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct UserIdentitySummary {
    /// Identity-broker id (`oidc:google`, `oidc:github`, …).
    #[schema(example = "oidc:github")]
    pub provider: String,
    /// The user's id at the provider.
    #[schema(example = "8675309")]
    pub external_user_id: String,
    /// Operator-facing label for the identity, when one was set.
    #[schema(example = "sam-reader")]
    pub label: Option<String>,
}

/// A profile picture an identity provider supplied for a user.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct UserSsoPictureSummary {
    /// The linked identity the picture came from.
    #[schema(example = 12)]
    pub identity_id: i64,
    /// Identity-broker id (`oidc:google`, `oidc:github`, …).
    #[schema(example = "oidc:github")]
    pub provider: String,
    /// HTTPS URL of the picture at the provider or its CDN.
    #[schema(example = "https://avatars.githubusercontent.com/u/8675309")]
    pub picture_url: String,
    /// Same-origin 128 px copy of `picture_url` for the web app to show,
    /// when this node can sign it.
    #[schema(
        example = "/api/images/aHR0cHM6Ly9hdmF0YXJzLmdpdGh1YnVzZXJjb250ZW50LmNvbS91Lzg2NzUzMDk.N14rqh66Bok9-eCqJKBNoQ"
    )]
    pub picture_path: Option<String>,
    /// RFC 3339 time the identity last signed in, when it has.
    #[schema(example = "2026-10-27T18:40:02+00:00")]
    pub last_used_at: Option<String>,
}

impl UserSsoPictureSummary {
    /// Restates a stored picture row for the wire.
    ///
    /// # Arguments
    ///
    /// * `picture` - The row to restate.
    /// * `covers` - Signs the same-origin `picture_path`.
    fn from_record(
        picture: &bookclerk_library::UserSsoPicture,
        covers: &crate::covers::CoverService,
    ) -> Self {
        Self {
            identity_id: picture.identity_id,
            provider: picture.provider.clone(),
            picture_url: picture.picture_url.clone(),
            picture_path: covers.thumb_src(&picture.picture_url),
            last_used_at: picture.last_used_at.map(|t| t.to_rfc3339()),
        }
    }
}

/// One user in the list `GET /api/users` returns: the summary plus
/// presence, avatar and connection details for administration.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct UserListEntry {
    /// The user's profile, role and status.
    #[serde(flatten)]
    pub summary: UserSummary,
    /// What the mail service reported about the user's address, by the
    /// newest account mail to it: `bounced` (it takes no mail) or
    /// `complaint` (the mail was marked as spam). Null when nothing was.
    #[schema(example = "bounced")]
    pub email_problem: Option<String>,
    /// Whether the user has a portal session that has not expired.
    #[schema(example = true)]
    pub online: bool,
    /// RFC 3339 time of the most recent activity on an unexpired portal
    /// session, when the user is online.
    #[schema(example = "2026-10-28T09:15:10+00:00")]
    pub last_active_at: Option<String>,
    /// RFC 3339 time of the last authenticated portal activity; kept
    /// after the session ends.
    #[schema(example = "2026-10-28T09:15:10+00:00")]
    pub last_seen_at: Option<String>,
    /// Whether an uploaded avatar is stored for the user.
    #[schema(example = false)]
    pub has_avatar: bool,
    /// Which avatar the user shows: `auto`, `upload`, `gravatar`, or an
    /// identity's picture.
    #[schema(example = "auto")]
    pub avatar_source: String,
    /// SHA-256 digest of the user's email for Gravatar, when they have one.
    #[schema(example = "c5e3d8f1a9b24e7b6f0c2a1d4e8b9f3a7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f")]
    pub gravatar_hash: Option<String>,
    /// Pictures the user's identity providers supplied.
    pub sso_pictures: Vec<UserSsoPictureSummary>,
    /// The most recent unfinished listen within the last 30 minutes, if any.
    pub listening: Option<bookclerk_library::UserListeningHint>,
    /// Storefront and integration accounts linked to the user.
    pub integrations: Vec<bookclerk_library::UserIntegrationHint>,
    /// What the user may do here (the member controls that apply to them;
    /// see `GET /api/users/{id}/controls` for the default and overrides).
    pub controls: bookclerk_control_plane::MemberControls,
    /// External sign-in identities linked to the user.
    pub identities: Vec<UserIdentitySummary>,
}

/// Body of `GET /api/users`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct UserListResponse {
    /// Every first-party user.
    pub users: Vec<UserListEntry>,
}

/// Body of a user change that succeeded: the user as stored afterwards.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct UserChangeResponse {
    /// Always true; the status code says the change was applied.
    #[schema(example = true)]
    pub ok: bool,
    /// The user after the change.
    pub user: UserSummary,
}

/// Body of a `409 Conflict` from a user change that would leave the
/// library without an owner or administrator.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct UserChangeConflict {
    /// Why the change was refused: `last_owner` or `last_administrator`.
    #[schema(example = "last_owner")]
    pub error: &'static str,
}

/// Body of a `400 Bad Request` from a user change with an invalid email.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct UserChangeInvalid {
    /// Machine slug for the rejected value.
    #[schema(example = "invalid_email")]
    pub error: &'static str,
    /// A sentence to show the person who made the request.
    #[schema(example = "Enter a valid email address.")]
    pub message: &'static str,
}

/// Body of `POST /api/users`: the new user and, when one was asked for,
/// the invite that lets them claim it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct UserCreatedResponse {
    /// Always true; the status code says the user was created.
    #[schema(example = true)]
    pub ok: bool,
    /// The user as created.
    pub user: UserSummary,
    /// Opaque single-use claim ticket, when `mint_invite` was true.
    #[schema(example = "7Qf3kZp0wL2mN9xT1cRb8vHd")]
    pub claim_ticket: Option<String>,
    /// Invite link that redeems the claim ticket, when one was minted.
    #[schema(example = "https://books.example.com/invite?ticket=7Qf3kZp0wL2mN9xT1cRb8vHd")]
    pub invite_url: Option<String>,
    /// True when the invite was mailed to the user's address instead of
    /// returned: account mail is ready and the user has an email address.
    /// The ticket is minted when the mail is sent, so `claim_ticket` and
    /// `invite_url` are then empty.
    #[schema(example = false)]
    pub invite_emailed: bool,
}

/// Body of `POST /api/users/{id}/claim-ticket`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct UserClaimTicketResponse {
    /// Always true; the status code says the ticket was minted.
    #[schema(example = true)]
    pub ok: bool,
    /// Opaque single-use claim ticket for the user.
    #[schema(example = "7Qf3kZp0wL2mN9xT1cRb8vHd")]
    pub claim_ticket: String,
    /// Invite link that redeems the claim ticket.
    #[schema(example = "https://books.example.com/invite?ticket=7Qf3kZp0wL2mN9xT1cRb8vHd")]
    pub invite_url: String,
}

/// Body of `POST /api/users/{id}/reset-password`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct UserPasswordResetResponse {
    /// Always true; the status code says the password was cleared.
    #[schema(example = true)]
    pub ok: bool,
    /// Opaque single-use claim ticket that lets the user set a new password.
    #[schema(example = "7Qf3kZp0wL2mN9xT1cRb8vHd")]
    pub claim_ticket: String,
    /// How many of the user's portal sessions were signed out.
    #[schema(example = 2)]
    pub revoked_sessions: u64,
}

/// Body of `DELETE /api/users/{id}`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct UserDeletedResponse {
    /// Always true; the status code says the user was deleted.
    #[schema(example = true)]
    pub ok: bool,
}

/// List sessions for the current principal only (not every operator session).
#[utoipa::path(
    get,
    path = "/api/auth/sessions",
    responses(
        (status = 200, description = "The caller's sessions, whichever of their identities they signed in through.", body = SessionsResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 404, description = "The impersonated user has no sign-in identity."),
        (status = 500, description = "The sessions could not be read."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn list_sessions(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<SessionsResponse>, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    if let Some(op) = resolve_operator_session(&state, &auth, &headers).await? {
        // Impersonating → show the target user's portal sessions.
        if let Some(target_id) = op.impersonating_user_id {
            let identities = user_identity_ids(&library, target_id).await?;
            if identities.is_empty() {
                return Err(StatusCode::NOT_FOUND.into());
            }
            return Ok(Json(SessionsResponse {
                sessions: portal_session_rows(&library, &identities, None).await?,
            }));
        }
        let current_id = library
            .get_operator_session(&op.token_hash)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
            .map(|s| s.id);
        let elevated_from = op.elevated_from_user_id;
        let rows = library
            .list_operator_sessions()
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let sessions = rows
            .into_iter()
            .filter(|s| s.elevated_from_user_id == elevated_from)
            .map(|s| {
                SessionView::Operator(OperatorSessionView {
                    id: s.id,
                    created_at: s.created_at.to_rfc3339(),
                    last_used_at: s.last_used_at.map(|t| t.to_rfc3339()),
                    expires_at: s.expires_at.to_rfc3339(),
                    elevated: s.elevated_from_user_id.is_some(),
                    impersonating_user_id: s.impersonating_user_id,
                    is_current: current_id == Some(s.id),
                    client_label: s.client_label,
                    device_type: s.device_type,
                    user_agent: s.user_agent,
                })
            })
            .collect();
        return Ok(Json(SessionsResponse { sessions }));
    }
    if !auth.enabled || authorize_operator_bearer_only(&auth, &headers) {
        // Bearer-only: no durable session rows to list for "this device".
        return Ok(Json(SessionsResponse {
            sessions: Vec::new(),
        }));
    }
    let identity = require_portal_identity(&library, &headers).await?;
    let current_portal = cookie_value(&headers, PORTAL_SESSION_COOKIE)
        .map(|raw| hash_token(&raw))
        .or_else(|| crate::clerk_token::clerk_token_from_headers(&headers).map(hash_token));
    let identities = person_identity_ids(&library, &identity).await?;
    Ok(Json(SessionsResponse {
        sessions: portal_session_rows(&library, &identities, current_portal.as_deref()).await?,
    }))
}

/// Every identity a user signs in through: the local one and any linked
/// from an identity provider or integration.
async fn user_identity_ids(
    library: &bookclerk_library::LibraryStore,
    user_id: i64,
) -> Result<Vec<i64>, StatusCode> {
    Ok(library
        .list_portal_identities_for_user(user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .into_iter()
        .map(|identity| identity.id)
        .collect())
}

/// Every identity of the person signed in as `identity`; only that one
/// when it belongs to no user.
async fn person_identity_ids(
    library: &bookclerk_library::LibraryStore,
    identity: &bookclerk_library::PortalIdentity,
) -> Result<Vec<i64>, StatusCode> {
    match identity.user_id {
        Some(user_id) => user_identity_ids(library, user_id).await,
        None => Ok(vec![identity.id]),
    }
}

/// Portal session records of `identities`, newest first, marking the current hashed cookie when provided.
async fn portal_session_rows(
    library: &bookclerk_library::LibraryStore,
    identities: &[i64],
    current_token_hash: Option<&str>,
) -> Result<Vec<SessionView>, StatusCode> {
    let mut sessions = Vec::new();
    for identity in identities {
        sessions.extend(
            library
                .list_portal_session_records_for_identity(*identity)
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
        );
    }
    sessions.sort_by_key(|row| std::cmp::Reverse(row.id));
    Ok(sessions
        .into_iter()
        .map(|row| {
            let is_current = current_token_hash
                .map(|h| h == row.token_hash.as_str())
                .unwrap_or(false);
            SessionView::Portal(PortalSessionView {
                id: row.id,
                created_at: row.created_at,
                expires_at: row.expires_at,
                last_used_at: row.last_used_at,
                is_current,
                client_label: row.client_label,
                device_type: row.device_type,
                user_agent: row.user_agent,
                channel: row.kind,
            })
        })
        .collect())
}

/// Revoke a session by id. Operators may revoke any operator session, or
/// one of the person they act as; portal users may only revoke their own.
#[utoipa::path(
    delete,
    path = "/api/auth/sessions/{id}",
    params(("id" = i64, Path, description = "Session id.")),
    responses(
        (status = 200, description = "The session was revoked.", body = OkResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 404, description = "No such session, or it belongs to someone else."),
        (status = 500, description = "The session could not be deleted."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn revoke_session(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> Result<Json<OkResponse>, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    // The list shows the impersonated person's sessions, so the id is one of
    // those and never an operator session's.
    let acting_as = resolve_operator_session(&state, &auth, &headers)
        .await?
        .and_then(|op| op.impersonating_user_id);
    if let Some(target_id) = acting_as {
        let identities = user_identity_ids(&library, target_id).await?;
        let ok = library
            .delete_portal_session_by_id(id, &identities)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if !ok {
            return Err(StatusCode::NOT_FOUND.into());
        }
        let _ = library
            .insert_security_audit_event(
                "operator",
                "session_revoke",
                Some(&format!(r#"{{"id":{id},"user_id":{target_id}}}"#)),
            )
            .await;
        return Ok(Json(OkResponse::OK));
    }
    if !auth.enabled || authorize_operator(&state, &auth, &headers).await? {
        let ok = library
            .delete_operator_session_by_id(id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if !ok {
            return Err(StatusCode::NOT_FOUND.into());
        }
        let _ = library
            .insert_security_audit_event(
                "operator",
                "session_revoke",
                Some(&format!(r#"{{"id":{id}}}"#)),
            )
            .await;
        return Ok(Json(OkResponse::OK));
    }
    let identity = require_portal_identity(&library, &headers).await?;
    let identities = person_identity_ids(&library, &identity).await?;
    let ok = library
        .delete_portal_session_by_id(id, &identities)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if !ok {
        // Horizontal privilege: session exists but not ours → 404 (not 403).
        return Err(StatusCode::NOT_FOUND.into());
    }
    let _ = library
        .insert_security_audit_event(
            &format!("user:{}", identity.user_id.unwrap_or(0)),
            "session_revoke",
            Some(&format!(r#"{{"id":{id}}}"#)),
        )
        .await;
    Ok(Json(OkResponse::OK))
}

/// How long a portal session counts as "recent" for a user's own authenticator changes.
#[doc(hidden)]
pub const RECENT_AUTH_WINDOW: ChronoDuration = ChronoDuration::minutes(15);

/// Require a recently minted portal session or the user's current password.
///
/// # Errors
///
/// Returns the HTTP status the route answers with when the caller is not allowed, the request is malformed or the store fails.
#[doc(hidden)]
pub async fn require_recent_portal_reauth(
    state: &AppState,
    headers: &HeaderMap,
    user_id: i64,
    current_password: Option<&str>,
) -> Result<(), StatusCode> {
    let library = state.library_snapshot().await;
    if let Some(raw) = cookie_value(headers, PORTAL_SESSION_COOKIE) {
        if let Ok(Some(created)) = library.portal_session_created_at(&hash_token(&raw)).await {
            if Utc::now() - created <= RECENT_AUTH_WINDOW {
                return Ok(());
            }
        }
    }
    let current = current_password
        .filter(|s| !s.is_empty())
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let hash = library
        .get_user_password_hash(user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let auth = state.auth_snapshot().await;
    recheck_account_password(&auth, user_id, current, &hash)
        .await?
        .into_gate_result()
}

#[must_use]
/// Maps a prefs string onto a known SPA view; unknown values become `discover`.
pub fn normalize_default_view(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "library" => String::from("library"),
        "accounts" => String::from("accounts"),
        "wishlist" => String::from("wishlist"),
        _ => String::from("discover"),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[tokio::test]
    async fn login_throttle_locks_after_max_failures() {
        let auth = OperatorAuthState::new("secret-token".into(), 12, true, 3, 30);
        assert!(auth.login_throttle_check("127.0.0.1").await.is_none());
        assert!(auth.record_login_failure("127.0.0.1").await.is_none());
        assert!(auth.record_login_failure("127.0.0.1").await.is_none());
        let locked = auth.record_login_failure("127.0.0.1").await;
        assert!(locked.is_some());
        // A locked bucket refuses further attempts even with a valid token.
        let retry = auth.login_throttle_check("127.0.0.1").await;
        assert!(retry.is_some());
        // Throttling is per client key.
        assert!(auth.login_throttle_check("10.0.0.2").await.is_none());
        auth.clear_login_failures("127.0.0.1").await;
        assert!(auth.login_throttle_check("127.0.0.1").await.is_none());
    }

    /// An attempt that outlives its window takes back nothing counted since.
    #[tokio::test]
    async fn a_late_withdrawal_leaves_a_newer_window_alone() {
        let auth = OperatorAuthState::new("secret-token".into(), 12, true, 2, 1);
        let old = auth.begin_login_attempt("10.0.0.1").await.expect("old");
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let _ = auth.begin_login_attempt("10.0.0.1").await.expect("first");
        let last = auth.begin_login_attempt("10.0.0.1").await.expect("last");
        assert!(last.lockout().is_some());
        auth.withdraw_login_attempt(&old).await;
        assert!(auth.begin_login_attempt("10.0.0.1").await.is_err());
        auth.withdraw_login_attempt(&last).await;
        assert!(auth.begin_login_attempt("10.0.0.1").await.is_ok());
    }

    /// Read-only requests remember a lookup for the rest of the request;
    /// other methods, and code outside a request, never do.
    #[tokio::test]
    async fn only_read_only_requests_memoize_portal_lookups() {
        use tower::ServiceExt as _;
        async fn remembers() -> &'static str {
            memoize_portal("session:k".into(), None);
            match (memoized_portal("session:k"), memoized_portal("card:k")) {
                (Some(None), None) => "kept",
                (None, None) => "not kept",
                _ => "wrong",
            }
        }
        let app = axum::Router::new()
            .route("/", axum::routing::get(remembers).post(remembers))
            .layer(axum::middleware::from_fn(with_request_memo));
        for (method, expected) in [("GET", "kept"), ("POST", "not kept")] {
            let request = axum::http::Request::builder()
                .method(method)
                .uri("/")
                .body(axum::body::Body::empty())
                .unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            let body = axum::body::to_bytes(response.into_body(), 64)
                .await
                .unwrap();
            assert_eq!(body, expected.as_bytes(), "{method}");
        }
        memoize_portal("session:k".into(), None);
        assert!(memoized_portal("session:k").is_none());
    }

    #[test]
    fn too_many_requests_sets_retry_after_and_json() {
        let res = too_many_requests(Duration::from_secs(45));
        assert_eq!(res.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(res.headers().get(header::RETRY_AFTER).unwrap(), "45");
        assert_eq!(
            res.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json"
        );
    }

    #[test]
    fn token_grace_accepts_previous_until_deadline() {
        let previous = OperatorAuthState::new("old-token-value".into(), 12, true, 5, 30);
        let mut next = OperatorAuthState::new("new-token-value".into(), 12, true, 5, 30);
        next.install_token_grace_from(&previous, Duration::from_secs(30));
        assert!(next.token_matches("new-token-value"));
        assert!(next.token_matches("old-token-value"));
        assert!(!next.token_matches("other-token-value"));
    }

    #[test]
    fn trusted_proxy_uses_x_forwarded_for() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            HeaderValue::from_static("203.0.113.10, 10.0.0.1"),
        );
        let peer = "10.0.0.1".parse().unwrap();
        let key = resolve_client_ip_key(Some(peer), &headers, &["10.0.0.1".into()]);
        assert_eq!(key, "203.0.113.10");
        let untrusted = resolve_client_ip_key(Some(peer), &headers, &[]);
        assert_eq!(untrusted, "10.0.0.1");
    }

    /// Headers holding one line per value of `name`, in order.
    fn header_lines(name: &'static str, lines: &[&'static str]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for line in lines {
            headers.append(name, HeaderValue::from_static(line));
        }
        headers
    }

    #[test]
    fn spoofed_leftmost_forwarded_for_is_ignored() {
        // nginx's `$proxy_add_x_forwarded_for` appends the real client to
        // whatever the client sent, so the forged value is on the left.
        let headers = header_lines("x-forwarded-for", &["198.51.100.7, 203.0.113.10"]);
        let peer = "10.0.0.1".parse().unwrap();
        let key = resolve_client_ip_key(Some(peer), &headers, &["10.0.0.1".into()]);
        assert_eq!(key, "203.0.113.10");
    }

    #[test]
    fn forwarded_for_skips_every_trusted_hop() {
        let headers = header_lines(
            "x-forwarded-for",
            &["198.51.100.7, 203.0.113.10", "10.0.0.2"],
        );
        let peer = "10.0.0.1".parse().unwrap();
        let trusted = ["10.0.0.0/24".to_string()];
        assert_eq!(
            resolve_client_ip_key(Some(peer), &headers, &trusted),
            "203.0.113.10"
        );
        let all_trusted = header_lines("x-forwarded-for", &["10.0.0.9, 10.0.0.2"]);
        assert_eq!(
            resolve_client_ip_key(Some(peer), &all_trusted, &trusted),
            "10.0.0.9"
        );
    }

    #[test]
    fn unreadable_forwarded_for_hop_falls_back_to_the_peer() {
        let peer = "10.0.0.1".parse().unwrap();
        let trusted = ["10.0.0.1".to_string()];
        let garbage = header_lines("x-forwarded-for", &["203.0.113.10, unknown"]);
        assert_eq!(
            resolve_client_ip_key(Some(peer), &garbage, &trusted),
            "10.0.0.1"
        );
        // A bad hop left of the client is never read.
        let left_garbage = header_lines("x-forwarded-for", &["unknown, 203.0.113.10"]);
        assert_eq!(
            resolve_client_ip_key(Some(peer), &left_garbage, &trusted),
            "203.0.113.10"
        );
        let empty = header_lines("x-forwarded-for", &[""]);
        assert_eq!(
            resolve_client_ip_key(Some(peer), &empty, &trusted),
            "10.0.0.1"
        );
    }

    #[test]
    fn rfc7239_forwarded_uses_rightmost_untrusted_for() {
        let peer = "10.0.0.1".parse().unwrap();
        let trusted = ["10.0.0.0/24".to_string()];
        let headers = header_lines(
            "forwarded",
            &[
                "for=198.51.100.7;proto=https, For=\"[2001:db8::5]:4711\"",
                "for=10.0.0.2:80;by=10.0.0.1",
            ],
        );
        assert_eq!(
            resolve_client_ip_key(Some(peer), &headers, &trusted),
            "2001:db8::/64"
        );
        let v4 = header_lines("forwarded", &["for=198.51.100.7, for=203.0.113.10:443"]);
        assert_eq!(
            resolve_client_ip_key(Some(peer), &v4, &trusted),
            "203.0.113.10"
        );
        let obfuscated = header_lines("forwarded", &["for=203.0.113.10, for=_hidden"]);
        assert_eq!(
            resolve_client_ip_key(Some(peer), &obfuscated, &trusted),
            "10.0.0.1"
        );
        let no_for = header_lines("forwarded", &["proto=https"]);
        assert_eq!(
            resolve_client_ip_key(Some(peer), &no_for, &trusted),
            "10.0.0.1"
        );
    }

    #[test]
    fn x_forwarded_for_wins_over_forwarded() {
        let peer = "10.0.0.1".parse().unwrap();
        let mut headers = header_lines("x-forwarded-for", &["203.0.113.10"]);
        headers.append("forwarded", HeaderValue::from_static("for=198.51.100.7"));
        assert_eq!(
            resolve_client_ip_key(Some(peer), &headers, &["10.0.0.1".into()]),
            "203.0.113.10"
        );
    }

    #[tokio::test]
    async fn last_administrator_conflict_body() {
        use axum::http::StatusCode;
        use http_body_util::BodyExt;

        let resp = last_administrator_response();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let body: serde_json::Value =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body, serde_json::json!({"error": "last_administrator"}));
    }
}
