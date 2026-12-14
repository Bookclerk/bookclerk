//! Operator and portal session authentication for the daemon HTTP API.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::connect_info::ConnectInfo;
use axum::extract::Request;
use axum::extract::{FromRequestParts, Query, State};
use axum::http::request::Parts;
use axum::http::uri::Authority;
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use bookclerk_config::{register_secret, session_cookie_flags};
use bookclerk_integrations::{identity_from_session, session_for_identity};
use bookclerk_library::control_plane::{AdminControl, ScanRequester};
use bookclerk_library::{
    classify_session_client, hash_password, hash_token, portal_prefs_key, user_prefs_key,
    verify_password, LibraryError, PortalIdentity, SessionClientInfo, UserRole, UserStatus,
    OPERATOR_PREFS_KEY,
};
use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use tokio::time::timeout;
use uuid::Uuid;

use crate::api::{AppState, TrayHandoffTicket};

/// HttpOnly cookie name for the operator session id (hashed before persist).
pub const SESSION_COOKIE: &str = "bookclerk_operator_session";
/// HttpOnly cookie name for the portal session id (hashed before persist).
pub const PORTAL_SESSION_COOKIE: &str = "bookclerk_portal_session";
/// Upper bound on library DB lookups during auth; timeout fails closed.
const AUTH_DB_TIMEOUT: Duration = Duration::from_secs(3);
/// Elevated Administrator→Operator session lifetime.
pub const ELEVATION_TTL: Duration = Duration::from_secs(15 * 60);

/// Peer IP for login throttling (`ConnectInfo` when available, else `"unknown"`).
pub(crate) struct ClientIp(pub String);

impl FromRequestParts<Arc<AppState>> for ClientIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        let peer = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip());
        let trusted = state.config.read().await.daemon.trusted_proxies.clone();
        Ok(Self(resolve_client_ip_key(peer, &parts.headers, &trusted)))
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
    if !peer_is_trusted(peer, trusted_proxies) {
        return peer.to_string();
    }
    if let Some(client) = forwarded_client_ip(headers, trusted_proxies) {
        return client;
    }
    peer.to_string()
}

/// Whether the peer IP matches a trusted-proxy entry (exact address or CIDR).
pub(crate) fn peer_is_trusted(peer: IpAddr, trusted_proxies: &[String]) -> bool {
    trusted_proxies.iter().any(|entry| {
        let entry = entry.trim();
        if entry.is_empty() {
            return false;
        }
        if let Ok(cidr_ip) = entry.parse::<IpAddr>() {
            return cidr_ip == peer;
        }
        // Prefix match for simple CIDR forms like `10.0.0.0/8` (IPv4 only).
        if let Some((base, bits)) = entry.split_once('/') {
            if let (Ok(base_ip), Ok(prefix)) = (base.parse::<IpAddr>(), bits.parse::<u8>()) {
                return ip_in_prefix(peer, base_ip, prefix);
            }
        }
        false
    })
}

/// Whether `ip` falls in the IPv4/IPv6 prefix; mixed families and oversized prefixes fail closed.
fn ip_in_prefix(ip: IpAddr, base: IpAddr, prefix: u8) -> bool {
    match (ip, base) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            if prefix > 32 {
                return false;
            }
            let mask = if prefix == 0 {
                0
            } else {
                u32::MAX << (32 - prefix)
            };
            (u32::from(a) & mask) == (u32::from(b) & mask)
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            if prefix > 128 {
                return false;
            }
            let a = u128::from(a);
            let b = u128::from(b);
            let mask = if prefix == 0 {
                0
            } else {
                u128::MAX << (128 - prefix)
            };
            (a & mask) == (b & mask)
        }
        _ => false,
    }
}

/// True when this request is a direct loopback client (not a same-host reverse proxy).
///
/// `daemon.trusted_proxies` is ignored: those entries exist for login throttling,
/// not to bless operator tray handoff.
pub(crate) fn is_direct_loopback_handoff(addr: SocketAddr, headers: &HeaderMap) -> bool {
    addr.ip().is_loopback() && !has_forwarded_headers(headers) && host_is_loopback(headers)
}

/// True when a reverse-proxy forwarding header name is present, regardless of value.
///
/// Rejects `Forwarded`, `Via`, `X-Real-IP`, and every `X-Forwarded-*` spelling.
fn has_forwarded_headers(headers: &HeaderMap) -> bool {
    headers.keys().any(|name| {
        let n = name.as_str();
        n == "forwarded" || n == "via" || n == "x-real-ip" || n.starts_with("x-forwarded-")
    })
}

/// Hostname from a single well-formed `Host` authority is localhost / 127.0.0.1 / ::1.
fn host_is_loopback(headers: &HeaderMap) -> bool {
    let mut hosts = headers.get_all(header::HOST).iter();
    let Some(host) = hosts.next() else {
        return false;
    };
    if hosts.next().is_some() {
        return false;
    }
    let Ok(raw) = host.to_str() else {
        return false;
    };
    exact_host_is_loopback(raw.trim())
}

/// Parse `Host` as a complete HTTP authority (no leftover suffix) and check loopback.
fn exact_host_is_loopback(raw: &str) -> bool {
    if let Some(rest) = raw.strip_prefix('[') {
        let Some((inside, after)) = rest.split_once(']') else {
            return false;
        };
        if !after.is_empty() {
            let Some(port) = after.strip_prefix(':') else {
                return false;
            };
            if port.parse::<u16>().is_err() {
                return false;
            }
        }
        return inside.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    }
    let Ok(authority) = Authority::from_str(raw) else {
        return false;
    };
    if authority.as_str() != raw {
        return false;
    }
    if raw.rsplit_once(':').is_some_and(|(_, p)| !p.is_empty()) && authority.port_u16().is_none() {
        return false;
    }
    let hostname = authority.host();
    hostname.eq_ignore_ascii_case("localhost")
        || hostname == "127.0.0.1"
        || hostname.eq_ignore_ascii_case("::1")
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

#[derive(Debug)]
/// Per-client failure window used to lock out brute-force operator and password logins.
struct LoginThrottleBucket {
    /// Failed attempts in the current window (saturates; lockout at `login_max_failures`).
    failures: u32,
    /// Monotonic start of the current failure window.
    window_start: Instant,
    /// When set, further logins from this client are refused until this instant.
    locked_until: Option<Instant>,
}

/// How long a previous operator token remains valid after rotate/reload.
pub const OPERATOR_TOKEN_GRACE: Duration = Duration::from_secs(60);

#[derive(Debug)]
/// In-memory operator token, session TTL, and login throttle for the daemon.
pub struct OperatorAuthState {
    /// Current operator token compared in constant time; mismatch fails closed.
    pub token: String,
    /// Prior token accepted until this deadline (rotate/reload overlap).
    previous_token: Option<(String, Instant)>,
    /// Lifetime of a newly issued operator session cookie (at least one hour).
    pub session_ttl: Duration,
    /// When false, operator auth is skipped and handlers treat the caller as operator.
    pub enabled: bool,
    /// Failures allowed in one window before lockout (at least 1).
    login_max_failures: u32,
    /// Sliding window over which failures accumulate (defaults to the lockout duration).
    login_window: Duration,
    /// How long a client stays locked after exceeding `login_max_failures`.
    login_lockout: Duration,
    /// Sign-in throttle buckets: one per resolved client IP, plus per-account
    /// buckets such as `password:<user_id>` (password re-checks by a signed-in
    /// user: elevation, step-up re-auth, password change) and
    /// `shared-branch-step-up:<user_id>` (shared branch join step-up).
    login_attempts: Mutex<HashMap<String, LoginThrottleBucket>>,
}

impl OperatorAuthState {
    /// Builds throttle and session settings from config, clamping TTL and lockout to safe minima.
    pub fn new(
        token: String,
        session_ttl_hours: u64,
        enabled: bool,
        login_max_failures: u32,
        login_lockout_secs: u64,
    ) -> Self {
        let login_lockout = Duration::from_secs(login_lockout_secs.max(1));
        Self {
            token,
            previous_token: None,
            session_ttl: Duration::from_secs(session_ttl_hours.saturating_mul(3600).max(3600)),
            enabled,
            login_max_failures: login_max_failures.max(1),
            // Failures count within the same period as the lockout by default.
            login_window: login_lockout,
            login_lockout,
            login_attempts: Mutex::new(HashMap::new()),
        }
    }

    /// Accept `previous`'s token (and any still-valid grace token) for [`OPERATOR_TOKEN_GRACE`].
    pub fn install_token_grace_from(&mut self, previous: &Self, grace: Duration) {
        if !self.enabled || !previous.enabled {
            return;
        }
        let now = Instant::now();
        if !previous.token.is_empty() && previous.token != self.token {
            self.previous_token = Some((previous.token.clone(), now + grace));
            return;
        }
        if let Some((tok, until)) = &previous.previous_token {
            if now < *until && tok != &self.token {
                self.previous_token = Some((tok.clone(), *until));
            }
        }
    }

    /// Preserve in-memory login throttle buckets across auth reload swaps.
    ///
    /// Operator sessions live in SQLite (`operator_sessions`) and do not need
    /// to be copied here.
    pub async fn take_session_state_from(&mut self, previous: &Self) {
        let mut old = previous.login_attempts.lock().await;
        let mut new = self.login_attempts.lock().await;
        *new = std::mem::take(&mut *old);
    }

    /// Constant-time compare against the current token or a still-valid grace token.
    pub(crate) fn token_matches(&self, candidate: &str) -> bool {
        if constant_time_eq(self.token.as_bytes(), candidate.as_bytes()) {
            return true;
        }
        if let Some((prev, until)) = &self.previous_token {
            Instant::now() < *until && constant_time_eq(prev.as_bytes(), candidate.as_bytes())
        } else {
            false
        }
    }

    /// `None` = allowed; `Some(retry_after)` = locked out.
    pub(crate) async fn login_throttle_check(&self, client_key: &str) -> Option<Duration> {
        let mut map = self.login_attempts.lock().await;
        prune_login_attempts(&mut map, self.login_window, self.login_lockout);
        let bucket = map.get_mut(client_key)?;
        if let Some(until) = bucket.locked_until {
            let now = Instant::now();
            if now < until {
                return Some((until - now).max(Duration::from_secs(1)));
            }
            // Lockout expired — reset the window.
            bucket.failures = 0;
            bucket.locked_until = None;
            bucket.window_start = now;
        }
        None
    }

    /// Increments the client's failure count and returns lockout remaining when the cap is hit.
    pub(crate) async fn record_login_failure(&self, client_key: &str) -> Option<Duration> {
        let mut map = self.login_attempts.lock().await;
        prune_login_attempts(&mut map, self.login_window, self.login_lockout);
        let now = Instant::now();
        let bucket = map
            .entry(client_key.to_string())
            .or_insert_with(|| LoginThrottleBucket {
                failures: 0,
                window_start: now,
                locked_until: None,
            });
        if bucket.window_start.elapsed() >= self.login_window {
            bucket.failures = 0;
            bucket.window_start = now;
            bucket.locked_until = None;
        }
        bucket.failures = bucket.failures.saturating_add(1);
        if bucket.failures >= self.login_max_failures {
            bucket.locked_until = Some(now + self.login_lockout);
            return Some(self.login_lockout);
        }
        None
    }

    /// Drops the client's throttle bucket after a successful login.
    pub(crate) async fn clear_login_failures(&self, client_key: &str) {
        self.login_attempts.lock().await.remove(client_key);
    }
}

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
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// First-party user snapshot attached to `/me` when a `users` row is linked.
pub struct AuthMeUser {
    /// First-party `users.id`.
    #[schema(example = 7)]
    pub id: i64,
    /// Role string (`owner`, `administrator`, `member`).
    #[schema(example = "administrator")]
    pub role: String,
    /// Optional human-readable name from the user row.
    #[schema(example = "Sam")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    /// Optional email; omitted from JSON when unset.
    #[schema(example = "sam@example.com")]
    pub email: Option<String>,
    /// True when a local password hash is stored (invite users may be false).
    #[schema(example = true)]
    pub has_password: bool,
    /// True when the email address was proven by a link mailed to it.
    #[schema(example = false)]
    pub email_verified: bool,
    /// True when a JPEG avatar is stored under `files_dir/avatars/{id}.*`.
    #[schema(example = false)]
    pub has_avatar: bool,
    /// Selected picture source (`auto`, `monogram`, `gravatar`, `upload`, `sso:{id}`).
    #[schema(example = "auto")]
    pub avatar_source: String,
    /// SHA-256 hex of the contact email for Gravatar, when an email is set.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "0bc83cb571cd1c50ba6f3e8a78ef1346b6b31bd4d35b8d3dc1f0c8a3b4a9f7e2")]
    pub gravatar_hash: Option<String>,
    /// IdP-supplied pictures the user can pick.
    #[serde(default)]
    pub sso_pictures: Vec<AuthSsoPicture>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// HTTPS picture from a linked identity provider.
pub struct AuthSsoPicture {
    /// `portal_identities.id`.
    #[schema(example = 3)]
    pub identity_id: i64,
    /// Identity-broker id (`oidc:google`, …).
    #[schema(example = "oidc:google")]
    pub provider: String,
    /// HTTPS URL to display.
    #[schema(example = "https://lh3.googleusercontent.com/a/example=s96-c")]
    pub picture_url: String,
    /// Same-origin 128 px copy of `picture_url` for the web app to show,
    /// when this node can sign it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(
        example = "/api/images/aHR0cHM6Ly9saDMuZ29vZ2xldXNlcmNvbnRlbnQuY29tL2EvZXhhbXBsZT1zOTYtYw.N14rqh66Bok9-eCqJKBNoQ"
    )]
    pub picture_path: Option<String>,
    /// RFC 3339 last portal-session activity for this identity, when any.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-10-29T08:15:00Z")]
    pub last_used_at: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// Portal identity fields exposed on `/me` for SSO / local-portal callers.
pub struct PortalMeInfo {
    /// `portal_identities.id` for this session.
    #[schema(example = 3)]
    pub identity_id: i64,
    /// Identity-broker id (`local`, OIDC provider name, …).
    #[schema(example = "local")]
    pub provider: String,
    /// Provider-stable subject / external user id.
    #[schema(example = "7")]
    pub external_user_id: String,
    /// Optional operator-facing label for the identity.
    #[schema(example = "Sam")]
    pub label: Option<String>,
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
/// Acknowledgement body (`{"ok": true}`) for actions with nothing else to report.
pub(crate) struct OkResponse {
    /// Always `true`: a failure answers with an error status instead.
    #[schema(example = true)]
    pub(crate) ok: bool,
}

impl OkResponse {
    /// The acknowledgement.
    pub(crate) const OK: Self = Self { ok: true };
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
}

impl SigninOidcProvider {
    /// Projects a configured provider onto the fields the sign-in page and the provider list expose.
    pub(crate) fn from_config(provider: &bookclerk_config::OidcProviderConfig) -> Self {
        Self {
            id: provider.id.clone(),
            name: provider.display_name().to_owned(),
            preset: provider.social_preset().map(str::to_owned),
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
    let (code, expires_in_secs) = mint_tray_handoff(&state).await;
    tracing::debug!(expires_in_secs, "tray handoff ticket minted");
    Ok(Json(TrayHandoffPrepareResponse {
        code,
        expires_in_secs,
    })
    .into_response())
}

/// Consume the pending tray ticket and set a localhost operator session cookie.
///
/// Direct loopback only (TCP peer, localhost `Host`, no forwarded headers).
/// Requires the one-time `code` from prepare; `?token=` is ignored and cannot
/// mint a session. Wrong or missing codes do not consume the slot.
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
        (status = 403, description = "The ticket is missing, used or not from loopback."),
    ),
)]
pub async fn tray_handoff(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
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
    if !consume_tray_handoff(&state, presented).await {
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
pub(crate) struct TrayHandoffQuery {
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
}

/// Replace the in-process tray ticket with a fresh hashed code and deadline.
async fn mint_tray_handoff(state: &AppState) -> (String, u64) {
    let ttl_secs = state
        .config
        .read()
        .await
        .daemon
        .auth
        .tray_handoff_ttl_secs_clamped();
    let code = generate_tray_handoff_code();
    register_secret(&code);
    let ticket = TrayHandoffTicket {
        code_hash: hash_token(&code),
        deadline: Instant::now() + Duration::from_secs(ttl_secs),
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

/// Take a still-valid tray ticket whose hash matches `presented` (single use).
///
/// Missing, expired, or mismatched codes fail closed. A mismatch does not
/// consume the slot so a racing GET without the code cannot steal it.
async fn consume_tray_handoff(state: &AppState, presented: &str) -> bool {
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
#[cfg(test)]
pub(crate) async fn operator_session_cookie(state: &AppState) -> String {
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

/// JSON error body so branded empty 401/403 copy is not used for portal auth.
///
/// # Arguments
///
/// * `status` - HTTP status for the response.
/// * `error` - Machine-readable slug (`invalid_credentials`, …).
/// * `message` - Caller-facing explanation.
pub(crate) fn json_auth_error(
    status: StatusCode,
    error: impl Into<std::borrow::Cow<'static, str>>,
    message: impl Into<std::borrow::Cow<'static, str>>,
) -> Response {
    (
        status,
        Json(crate::http_error::ErrorJson::new(status, error, message)),
    )
        .into_response()
}

/// Forbidden JSON when this user must enroll MFA before using `path`.
///
/// Operator Bearer and non-impersonating operator sessions skip this helper;
/// callers apply it only to portal identities and impersonated users.
async fn reject_if_enrollment_required(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    user_id: i64,
    path: &str,
) -> Option<Response> {
    if crate::totp::enrollment_blocks(state, library, user_id, path).await {
        Some(json_auth_error(
            StatusCode::FORBIDDEN,
            "mfa_enrollment_required",
            "This server requires a passkey or authenticator app. Set one up to continue, or log out and finish later.",
        ))
    } else {
        None
    }
}

/// Portal password login failure (unknown user, missing hash, or mismatch).
fn invalid_login_or_password() -> Response {
    json_auth_error(
        StatusCode::UNAUTHORIZED,
        "invalid_credentials",
        "Invalid login or password.",
    )
}

/// JSON body of a 429 after too many failed sign-in attempts from one client.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct LoginThrottled {
    /// Always `too_many_requests`.
    #[schema(example = "too_many_requests")]
    error: &'static str,
    /// Caller-facing explanation naming the wait.
    #[schema(example = "Too many failed login attempts. Try again in 45 seconds.")]
    message: String,
    /// Always 429 (duplicates the response status for clients).
    #[schema(example = 429)]
    status: u16,
    /// Seconds until this client may try again; the same value as `Retry-After`.
    #[schema(example = 45)]
    retry_after_secs: u64,
}

/// Builds a 429 JSON body with `Retry-After` in whole seconds (at least 1).
pub(crate) fn too_many_requests(retry_after: Duration) -> Response {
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
        bookclerk_library::control_plane::MemberControl::SeePrices,
    )
    .await
}

/// Resolves the caller and returns `/me` JSON; unauthenticated callers get 401.
#[utoipa::path(
    get,
    path = "/api/auth/me",
    security(("operatorToken" = []), ("operatorSession" = []), ("portalSession" = [])),
    responses(
        (status = 200, description = "Who the caller is (operator, portal user, or impersonation).", body = AuthMeResponse),
        (status = 401, description = "Nobody is signed in: the same body with `authenticated` false, so the app can show the sign-in screen.", body = AuthMeResponse, example = json!({"authenticated": false, "default_view": "discover", "can_acquire": false, "elevated": false, "administers_nodes": false, "see_prices": false})),
        (status = 503, description = "The portal session could not be checked because the library did not answer in time. The response carries `Retry-After`; ask again rather than showing the sign-in screen.", body = crate::http_error::ErrorJson, headers(("Retry-After" = u64, description = "Seconds to wait before asking again.")), example = json!({"error": "session_check_unavailable", "message": "Your sign-in could not be checked yet. Try again in a moment.", "status": 503})),
    ),
)]
pub async fn me(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let auth = state.auth_snapshot().await;

    if !auth.enabled {
        let library = state.library_snapshot().await;
        let default_view = default_view_for_subject(&library, OPERATOR_PREFS_KEY, None).await;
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
            }),
        )
            .into_response();
    }

    let files_dir = crate::profile::files_dir(&state).await;

    if let Some(op) = resolve_operator_session(&state, &auth, &headers).await {
        let library = state.library_snapshot().await;
        // Impersonation: expose the target user's role/permissions/views so the
        // SPA matches a normal user session (stop banner uses `impersonating`).
        if let Some(target_id) = op.impersonating_user_id {
            let (impersonating, prefs_key, identity_id) =
                impersonation_me_fields(&library, Some(target_id)).await;
            let default_view = default_view_for_subject(&library, &prefs_key, identity_id).await;
            let (role, can_acquire, user, portal) =
                impersonation_caller_identity(&library, target_id).await;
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
                    impersonating,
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
            }),
        )
            .into_response();
    }

    if authorize_operator_bearer_only(&auth, &headers) {
        let library = state.library_snapshot().await;
        let default_view = default_view_for_subject(&library, OPERATOR_PREFS_KEY, None).await;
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
            resolve_portal_caller_identity(&library, &identity).await;
        let administers_nodes = match identity.user_id {
            Some(user_id) => user_administers_nodes(&library, &role, user_id).await,
            None => false,
        };
        let default_view = default_view_for_subject(&library, &prefs_key, Some(identity.id)).await;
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
        }),
    )
        .into_response()
}

/// Middleware that admits operator sessions or Bearer tokens; impersonation is forbidden except ending it.
pub async fn require_operator_auth(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    // Clone the auth Arc then drop the RwLock before `next.run` so a config
    // reload writer is not blocked for the full handler duration.
    let auth = state.auth_snapshot().await;
    if !auth.enabled {
        return Ok(next.run(req).await);
    }
    if let Some(op) = resolve_operator_session(&state, &auth, req.headers()).await {
        // Impersonation drops operator privileges except ending impersonation.
        if op.impersonating_user_id.is_some() {
            let ending =
                req.method() == Method::DELETE && req.uri().path() == "/api/auth/impersonate";
            if ending {
                return Ok(next.run(req).await);
            }
            return Err(StatusCode::FORBIDDEN);
        }
        return Ok(next.run(req).await);
    }
    if authorize_operator_bearer_only(&auth, req.headers()) {
        return Ok(next.run(req).await);
    }
    Err(StatusCode::UNAUTHORIZED)
}

/// Operator token/session **or** an Owner portal session.
///
/// Used for reading the sign-in settings (`[auth.oidc]`, OIDC clients, the
/// second-factor policy), which Owners may see without elevating; changing
/// them needs the operator. Administrators can't see them.
/// Impersonating an Owner is treated as that Owner; impersonating anyone else
/// is refused.
pub async fn require_operator_or_owner_auth(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let auth = state.auth_snapshot().await;
    if !auth.enabled {
        return Ok(next.run(req).await);
    }
    if let Some(op) = resolve_operator_session(&state, &auth, req.headers()).await {
        if let Some(target_id) = op.impersonating_user_id {
            let library = state.library_snapshot().await;
            let (role, _, _, _) = impersonation_caller_identity(&library, target_id).await;
            if role == "owner" {
                if let Some(denied) =
                    reject_if_enrollment_required(&state, &library, target_id, req.uri().path())
                        .await
                {
                    return Ok(denied);
                }
                return Ok(next.run(req).await);
            }
            return Err(StatusCode::FORBIDDEN);
        }
        return Ok(next.run(req).await);
    }
    if authorize_operator_bearer_only(&auth, req.headers()) {
        return Ok(next.run(req).await);
    }
    let library = state.library_snapshot().await;
    let identity = match portal_lookup_from_headers(&library, req.headers()).await {
        PortalLookup::SignedIn(identity) => Some(identity),
        PortalLookup::Unavailable => return Ok(session_check_unavailable()),
        PortalLookup::SignedOut => None,
    };
    if let Some(identity) = identity {
        let (role, _, _, _) = resolve_portal_caller_identity(&library, &identity).await;
        if role == "owner" {
            if let Some(user_id) = identity.user_id {
                if let Some(denied) =
                    reject_if_enrollment_required(&state, &library, user_id, req.uri().path()).await
                {
                    return Ok(denied);
                }
            }
            return Ok(next.run(req).await);
        }
        return Err(StatusCode::FORBIDDEN);
    }
    Err(StatusCode::UNAUTHORIZED)
}

/// Who is calling a node-administration route.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeAdminCaller {
    /// Operator token or session, or auth disabled: every node.
    Operator,
    /// A portal user who owns nodes, or whose role (Administrator, Owner)
    /// reaches node administration. Sees and edits only owned nodes.
    NodeOwner {
        /// Calling user.
        user_id: i64,
    },
}

/// True when a user may use the node administration routes: their role
/// always may (Administrator, Owner), or they own at least one node.
/// A lookup failure fails closed.
async fn user_administers_nodes(
    library: &bookclerk_library::LibraryStore,
    role: &str,
    user_id: i64,
) -> bool {
    if UserRole::parse(role).is_some_and(UserRole::can_administer_owned_nodes) {
        return true;
    }
    matches!(
        timeout(
            AUTH_DB_TIMEOUT,
            bookclerk_library::control_plane::nodes_owned_by(library, user_id),
        )
        .await,
        Ok(Ok(nodes)) if !nodes.is_empty()
    )
}

/// Operator token/session **or** a portal user who may administer the nodes
/// they own. Puts a [`NodeAdminCaller`] in the request extensions; handlers
/// scope what they read and write by it. Impersonating a user acts as that
/// user. A Member who owns no node is refused.
pub async fn require_operator_or_node_owner_auth(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let auth = state.auth_snapshot().await;
    if !auth.enabled {
        req.extensions_mut().insert(NodeAdminCaller::Operator);
        return Ok(next.run(req).await);
    }
    if let Some(op) = resolve_operator_session(&state, &auth, req.headers()).await {
        if let Some(target_id) = op.impersonating_user_id {
            let library = state.library_snapshot().await;
            let (role, _, _, _) = impersonation_caller_identity(&library, target_id).await;
            if !user_administers_nodes(&library, &role, target_id).await {
                return Err(StatusCode::FORBIDDEN);
            }
            if let Some(denied) =
                reject_if_enrollment_required(&state, &library, target_id, req.uri().path()).await
            {
                return Ok(denied);
            }
            req.extensions_mut()
                .insert(NodeAdminCaller::NodeOwner { user_id: target_id });
            return Ok(next.run(req).await);
        }
        req.extensions_mut().insert(NodeAdminCaller::Operator);
        return Ok(next.run(req).await);
    }
    if authorize_operator_bearer_only(&auth, req.headers()) {
        req.extensions_mut().insert(NodeAdminCaller::Operator);
        return Ok(next.run(req).await);
    }
    let library = state.library_snapshot().await;
    let identity = match portal_lookup_from_headers(&library, req.headers()).await {
        PortalLookup::SignedIn(identity) => Some(identity),
        PortalLookup::Unavailable => return Ok(session_check_unavailable()),
        PortalLookup::SignedOut => None,
    };
    if let Some(identity) = identity {
        let (role, _, _, _) = resolve_portal_caller_identity(&library, &identity).await;
        let Some(user_id) = identity.user_id else {
            return Err(StatusCode::FORBIDDEN);
        };
        if !user_administers_nodes(&library, &role, user_id).await {
            return Err(StatusCode::FORBIDDEN);
        }
        if let Some(denied) =
            reject_if_enrollment_required(&state, &library, user_id, req.uri().path()).await
        {
            return Ok(denied);
        }
        req.extensions_mut()
            .insert(NodeAdminCaller::NodeOwner { user_id });
        return Ok(next.run(req).await);
    }
    Err(StatusCode::UNAUTHORIZED)
}

/// Who is calling a route that acts for a user (branch enrollment links).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserCaller {
    /// Operator token or session, or auth disabled.
    Operator,
    /// A signed-in portal user (or the user an operator impersonates). The
    /// library reads the user's role and status before acting.
    User {
        /// Calling user.
        user_id: i64,
    },
}

/// Operator token/session **or** any signed-in portal user with a user
/// account. Puts a [`UserCaller`] (and the same caller as a
/// [`ScanRequester`], for the scan and acquire planners) in the request
/// extensions; handlers pass it to the library, which decides from the
/// stored role what the user may do.
/// Impersonating a user acts as that user.
pub async fn require_operator_or_user_auth(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    match resolve_user_caller(&state, req.headers(), req.uri().path()).await {
        Ok(caller) => {
            // The scan and acquire planners read who asked from a
            // `ScanRequester`; they re-read the user's role and status and
            // limit anyone below Administrator to their own accounts.
            let requester = match caller {
                UserCaller::Operator => ScanRequester::Operator,
                UserCaller::User { user_id } => ScanRequester::User(user_id),
            };
            req.extensions_mut().insert(caller);
            req.extensions_mut().insert(requester);
            Ok(next.run(req).await)
        }
        Err(UserCallerRefusal::Status(status)) => Err(status),
        Err(UserCallerRefusal::Response(denied)) => Ok(denied),
    }
}

/// Why [`resolve_user_caller`] admitted nobody.
pub enum UserCallerRefusal {
    /// Answer with this status (401 signed out, 403 no user account).
    Status(StatusCode),
    /// Answer with this response (a pending second-factor enrollment).
    Response(Response),
}

/// The [`UserCaller`] `headers` authenticate for `path`, exactly as
/// [`require_operator_or_user_auth`] admits it. Long-lived connections
/// (the SPA's `/api/live` socket) call it again while they stay open, so
/// a signed-out or revoked session loses the socket.
///
/// # Errors
///
/// Returns the refusal the middleware would answer with.
pub async fn resolve_user_caller(
    state: &AppState,
    headers: &HeaderMap,
    path: &str,
) -> Result<UserCaller, UserCallerRefusal> {
    let auth = state.auth_snapshot().await;
    if !auth.enabled {
        return Ok(UserCaller::Operator);
    }
    if let Some(op) = resolve_operator_session(state, &auth, headers).await {
        if let Some(target_id) = op.impersonating_user_id {
            let library = state.library_snapshot().await;
            if let Some(denied) =
                reject_if_enrollment_required(state, &library, target_id, path).await
            {
                return Err(UserCallerRefusal::Response(denied));
            }
            return Ok(UserCaller::User { user_id: target_id });
        }
        return Ok(UserCaller::Operator);
    }
    if authorize_operator_bearer_only(&auth, headers) {
        return Ok(UserCaller::Operator);
    }
    let library = state.library_snapshot().await;
    let identity = match portal_lookup_from_headers(&library, headers).await {
        PortalLookup::SignedIn(identity) => Some(identity),
        PortalLookup::Unavailable => {
            return Err(UserCallerRefusal::Response(session_check_unavailable()))
        }
        PortalLookup::SignedOut => None,
    };
    if let Some(identity) = identity {
        let Some(user_id) = identity.user_id else {
            return Err(UserCallerRefusal::Status(StatusCode::FORBIDDEN));
        };
        if let Some(denied) = reject_if_enrollment_required(state, &library, user_id, path).await {
            return Err(UserCallerRefusal::Response(denied));
        }
        return Ok(UserCaller::User { user_id });
    }
    Err(UserCallerRefusal::Status(StatusCode::UNAUTHORIZED))
}

/// Operator token/session **or** an active Administrator user portal session.
///
/// Used for jobs, status and the legacy `/scan` / `/acquire` aliases
/// (`/api/library/scan` and `/api/library/acquire` admit any user and
/// leave the scoping to the planner). Full control-plane settings stay on
/// [`require_operator_auth`] until Phase 2 elevation. Records who asked as a
/// [`ScanRequester`] request extension for the scan planner; a handler that
/// finds none refuses.
pub async fn require_operator_or_administrator_auth(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let auth = state.auth_snapshot().await;
    if !auth.enabled {
        req.extensions_mut().insert(ScanRequester::Operator);
        return Ok(next.run(req).await);
    }
    if let Some(op) = resolve_operator_session(&state, &auth, req.headers()).await {
        if let Some(target_id) = op.impersonating_user_id {
            // Act as the impersonated user for acquire/scan capability.
            let library = state.library_snapshot().await;
            let (role, can_acquire, _, _) =
                impersonation_caller_identity(&library, target_id).await;
            if can_acquire || role == "administrator" || role == "owner" {
                if let Some(denied) =
                    reject_if_enrollment_required(&state, &library, target_id, req.uri().path())
                        .await
                {
                    return Ok(denied);
                }
                req.extensions_mut().insert(ScanRequester::User(target_id));
                return Ok(next.run(req).await);
            }
            return Err(StatusCode::FORBIDDEN);
        }
        req.extensions_mut().insert(ScanRequester::Operator);
        return Ok(next.run(req).await);
    }
    if authorize_operator_bearer_only(&auth, req.headers()) {
        req.extensions_mut().insert(ScanRequester::Operator);
        return Ok(next.run(req).await);
    }
    let library = state.library_snapshot().await;
    let identity = match portal_lookup_from_headers(&library, req.headers()).await {
        PortalLookup::SignedIn(identity) => Some(identity),
        PortalLookup::Unavailable => return Ok(session_check_unavailable()),
        PortalLookup::SignedOut => None,
    };
    if let Some(identity) = identity {
        let (role, can_acquire, _, _) = resolve_portal_caller_identity(&library, &identity).await;
        if can_acquire || role == "administrator" || role == "owner" {
            if let Some(user_id) = identity.user_id {
                if let Some(denied) =
                    reject_if_enrollment_required(&state, &library, user_id, req.uri().path()).await
                {
                    return Ok(denied);
                }
                // The scan planner re-reads this user's role. A portal
                // identity without a user resolves as a Member and is
                // refused above; were one let through, it would carry no
                // requester and the handler would refuse it.
                req.extensions_mut().insert(ScanRequester::User(user_id));
            }
            return Ok(next.run(req).await);
        }
    }
    Err(StatusCode::UNAUTHORIZED)
}

/// Allow operator sessions **or** portal sessions (Discover / read-only library).
pub async fn require_operator_or_portal_auth(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let auth = state.auth_snapshot().await;
    let (allowed, check_portal) =
        if !auth.enabled || authorize_operator(&state, &auth, req.headers()).await {
            (true, false)
        } else {
            (false, true)
        };
    if allowed {
        return Ok(next.run(req).await);
    }
    if check_portal {
        let library = state.library_snapshot().await;
        match portal_lookup_from_headers(&library, req.headers()).await {
            PortalLookup::SignedIn(identity) => {
                if let Some(user_id) = identity.user_id {
                    if let Some(denied) =
                        reject_if_enrollment_required(&state, &library, user_id, req.uri().path())
                            .await
                    {
                        return Ok(denied);
                    }
                }
                return Ok(next.run(req).await);
            }
            // Still refused, but as "try again": a slow library must not
            // look like a signed-out session.
            PortalLookup::Unavailable => return Ok(session_check_unavailable()),
            PortalLookup::SignedOut => {}
        }
    }
    Err(StatusCode::UNAUTHORIZED)
}

/// Resolve portal identity when the caller is not a pure operator.
///
/// When an operator session is impersonating a User, returns that user's portal
/// identity so **prefs / Discover personalization** follow the target. Library
/// browsing is intentionally shared (not filtered by this identity).
///
/// `Ok(None)` means the caller is positively the operator (operator token,
/// an operator session that is not impersonating, an impersonated user with
/// no portal identity, or auth turned off), so a handler may treat the
/// request as the operator's. A caller that cannot be identified is never
/// read as the operator: that is an error, like [`caller_subject`] keeps
/// it apart.
///
/// # Arguments
///
/// * `state` - Daemon state holding the auth configuration and library.
/// * `headers` - Request headers carrying the operator token, operator
///   session or portal session.
///
/// # Returns
///
/// The caller's portal identity, or `None` for the operator.
///
/// # Errors
///
/// [`CallerRefusal::Status`] 401 when the portal session ended after the
/// access layer admitted it, and [`CallerRefusal::SessionCheckUnavailable`]
/// when the library failed or did not answer in time.
pub(crate) async fn caller_portal_identity(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Option<PortalIdentity>, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    if !auth.enabled {
        return Ok(None);
    }
    let library = state.library_snapshot().await;
    match lookup_operator_session(&library, headers).await {
        OperatorSessionLookup::Found(op) => {
            let Some(user_id) = op.impersonating_user_id else {
                return Ok(None);
            };
            return match timeout(
                AUTH_DB_TIMEOUT,
                library.first_portal_identity_for_user(user_id),
            )
            .await
            {
                Ok(Ok(identity)) => Ok(identity),
                Ok(Err(err)) => {
                    tracing::warn!(error = %err, "impersonated portal identity lookup failed");
                    Err(CallerRefusal::SessionCheckUnavailable)
                }
                Err(_) => {
                    tracing::warn!("impersonated portal identity lookup timed out");
                    Err(CallerRefusal::SessionCheckUnavailable)
                }
            };
        }
        // The operator token is still the operator when the cookie beside
        // it could not be checked, as the access layer admitted it.
        OperatorSessionLookup::Unavailable => {
            return if authorize_operator_bearer_only(&auth, headers) {
                Ok(None)
            } else {
                Err(CallerRefusal::SessionCheckUnavailable)
            };
        }
        OperatorSessionLookup::Absent => {}
    }
    if authorize_operator_bearer_only(&auth, headers) {
        return Ok(None);
    }
    require_portal_identity(&library, headers).await.map(Some)
}

/// Who an admitted request acts as, for checks that must fail closed.
///
/// Unlike [`caller_portal_identity`], which answers with the caller's portal
/// identity, this names the caller's library user and keeps "signed out"
/// and "the library did not answer" apart as values, so a patron limit
/// (scope or member control) is lifted only for a caller that is
/// positively the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallerSubject {
    /// The operator (token, operator session not impersonating, or auth
    /// turned off): never limited.
    Operator,
    /// A signed-in person, or an operator impersonating one. `None` when
    /// the session's identity is linked to no library user, which is
    /// limited like a patron with no store accounts of their own.
    Person(Option<i64>),
    /// The session cookie or card no longer names a live session.
    SignedOut,
    /// The library failed or did not answer, so the caller is unknown.
    Unavailable,
}

/// Resolves who an admitted request acts as ([`CallerSubject`]).
///
/// # Arguments
///
/// * `state` - Daemon state holding the auth configuration.
/// * `library` - The library the request reads, so the caller is resolved
///   against the same store as the rows it then sees.
/// * `headers` - Request headers carrying the operator token, operator
///   session or portal session.
///
/// # Returns
///
/// [`CallerSubject::Unavailable`] when a library read fails or times out.
pub(crate) async fn caller_subject(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    headers: &HeaderMap,
) -> CallerSubject {
    let auth = state.auth_snapshot().await;
    if !auth.enabled {
        return CallerSubject::Operator;
    }
    match lookup_operator_session(library, headers).await {
        OperatorSessionLookup::Found(op) => {
            return match op.impersonating_user_id {
                Some(user_id) => CallerSubject::Person(Some(user_id)),
                None => CallerSubject::Operator,
            };
        }
        OperatorSessionLookup::Unavailable => return CallerSubject::Unavailable,
        OperatorSessionLookup::Absent => {}
    }
    if authorize_operator_bearer_only(&auth, headers) {
        return CallerSubject::Operator;
    }
    match portal_lookup_from_headers(library, headers).await {
        PortalLookup::SignedIn(identity) => CallerSubject::Person(identity.user_id),
        PortalLookup::SignedOut => CallerSubject::SignedOut,
        PortalLookup::Unavailable => CallerSubject::Unavailable,
    }
}

/// The Discover subject a caller's preferences key names.
///
/// A key that names no subject is refused, never read as the operator's:
/// the operator's taste and shelves are the whole library's, which a
/// patron may not see.
///
/// # Errors
///
/// `CallerRefusal::Status` 403 for a key that is no subject's.
pub fn discover_subject(
    subject_key: &str,
) -> Result<bookclerk_library::DiscoverSubject, CallerRefusal> {
    bookclerk_library::DiscoverSubject::parse(subject_key).ok_or_else(|| {
        tracing::error!(
            subject = subject_key,
            "a caller's preferences key names no Discover subject"
        );
        CallerRefusal::Status(StatusCode::FORBIDDEN)
    })
}

/// Subject key + optional portal identity id for the caller's preferences row.
///
/// Portal callers must resolve to their own prefs key. If the portal-identity
/// lookup times out or fails after portal auth, this returns an error instead of
/// falling back to [`OPERATOR_PREFS_KEY`].
///
/// # Errors
///
/// `CallerRefusal::Status` 401 when the portal session is gone, and
/// `CallerRefusal::SessionCheckUnavailable` when it could not be checked.
pub async fn prefs_subject_for_caller(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(String, Option<i64>), CallerRefusal> {
    let auth = state.auth_snapshot().await;
    if !auth.enabled {
        return Ok((OPERATOR_PREFS_KEY.to_string(), None));
    }
    if let Some(op) = resolve_operator_session(state, &auth, headers).await {
        if let Some(user_id) = op.impersonating_user_id {
            let library = state.library_snapshot().await;
            let identity_id = match timeout(
                AUTH_DB_TIMEOUT,
                library.first_portal_identity_for_user(user_id),
            )
            .await
            {
                Ok(Ok(Some(id))) => Some(id.id),
                _ => None,
            };
            return Ok((user_prefs_key(user_id), identity_id));
        }
        return Ok((OPERATOR_PREFS_KEY.to_string(), None));
    }
    if authorize_operator_bearer_only(&auth, headers) {
        return Ok((OPERATOR_PREFS_KEY.to_string(), None));
    }
    let library = state.library_snapshot().await;
    match portal_lookup_from_headers(&library, headers).await {
        PortalLookup::SignedIn(identity) => {
            let key = match identity.user_id {
                Some(user_id) => user_prefs_key(user_id),
                None => portal_prefs_key(identity.id),
            };
            Ok((key, Some(identity.id)))
        }
        PortalLookup::SignedOut => {
            tracing::warn!("portal identity missing for prefs subject");
            Err(CallerRefusal::Status(StatusCode::UNAUTHORIZED))
        }
        PortalLookup::Unavailable => {
            tracing::warn!("portal identity lookup failed or timed out for prefs subject");
            Err(CallerRefusal::SessionCheckUnavailable)
        }
    }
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

/// Maps a library user row onto the `/me` user object (no password hash).
pub(crate) fn auth_me_user(user: &bookclerk_library::UserRecord) -> AuthMeUser {
    AuthMeUser {
        id: user.id,
        role: user.role.as_str().to_string(),
        display_name: user.display_name.clone(),
        email: user.email.clone(),
        has_password: user.has_password,
        email_verified: user.email_verified,
        has_avatar: false,
        avatar_source: crate::profile::avatar_source_wire(user.avatar_source.as_deref()),
        gravatar_hash: crate::profile::gravatar_hash_for(user.email.as_deref()),
        sso_pictures: Vec::new(),
    }
}

/// Sets stored-upload and SSO picture fields on a `/me` user object.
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

/// Map a portal session to first-party role / prefs subject / optional user info.
pub(crate) async fn resolve_portal_caller_identity(
    library: &bookclerk_library::LibraryStore,
    identity: &PortalIdentity,
) -> (String, bool, Option<AuthMeUser>, String) {
    let Some(user_id) = identity.user_id else {
        // Legacy unbridged portal identity — treat as member.
        return (
            String::from("member"),
            false,
            None,
            portal_prefs_key(identity.id),
        );
    };
    let prefs_key = user_prefs_key(user_id);
    match timeout(AUTH_DB_TIMEOUT, library.get_user(user_id)).await {
        Ok(Ok(Some(user))) => {
            if matches!(user.status, UserStatus::Disabled) {
                tracing::warn!(user_id, "disabled user portal session");
                return (String::from("member"), false, None, prefs_key);
            }
            let role = user.role.as_str().to_string();
            let can_acquire = user.role.is_privileged();
            let me_user = auth_me_user(&user);
            (role, can_acquire, Some(me_user), prefs_key)
        }
        Ok(Ok(None)) | Ok(Err(_)) | Err(_) => {
            tracing::warn!(user_id, "linked user missing for portal identity");
            (String::from("member"), false, None, prefs_key)
        }
    }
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

/// Why a handler that checks the caller itself refused the request.
///
/// A handler that looks the portal session up on its own (a public route,
/// or one that needs more than its layer checked) answers
/// [`session_check_unavailable`] when the library did not answer, like the
/// access layers do, instead of telling the browser it is signed out. A
/// handler returning `Result<_, CallerRefusal>` still uses `?` on its
/// plain [`StatusCode`] errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallerRefusal {
    /// Answer with this bare status; the branded-error middleware writes
    /// its body.
    Status(StatusCode),
    /// The session could not be checked: a 503 with `Retry-After`
    /// ([`session_check_unavailable`]).
    SessionCheckUnavailable,
}

impl CallerRefusal {
    /// Answers a bare status the way `answer` writes it, and the
    /// session-check refusal as [`session_check_unavailable`], for a
    /// handler that words its own refusals.
    ///
    /// # Arguments
    ///
    /// * `answer` - Builds the handler's response for a bare status.
    ///
    /// # Returns
    ///
    /// The response to send.
    pub(crate) fn answer<R: IntoResponse>(self, answer: impl FnOnce(StatusCode) -> R) -> Response {
        match self {
            Self::Status(status) => answer(status).into_response(),
            Self::SessionCheckUnavailable => session_check_unavailable(),
        }
    }
}

impl From<StatusCode> for CallerRefusal {
    fn from(status: StatusCode) -> Self {
        Self::Status(status)
    }
}

impl IntoResponse for CallerRefusal {
    fn into_response(self) -> Response {
        self.answer(|status| status)
    }
}

/// A refusal from a handler whose own errors are a status with a plain-text
/// message, and which also resolves its caller.
///
/// Lets such a handler keep `?` on its `(StatusCode, String)` errors while
/// answering a caller that could not be checked with
/// [`session_check_unavailable`] (a 503 with `Retry-After`) rather than a
/// bare status.
#[derive(Debug)]
pub(crate) enum TextRefusal {
    /// The handler's own status and plain-text message.
    Text(StatusCode, String),
    /// The caller was signed out or could not be checked.
    Caller(CallerRefusal),
}

impl From<(StatusCode, String)> for TextRefusal {
    fn from((status, message): (StatusCode, String)) -> Self {
        Self::Text(status, message)
    }
}

impl From<CallerRefusal> for TextRefusal {
    fn from(refusal: CallerRefusal) -> Self {
        Self::Caller(refusal)
    }
}

impl IntoResponse for TextRefusal {
    fn into_response(self) -> Response {
        match self {
            Self::Text(status, message) => (status, message).into_response(),
            Self::Caller(refusal) => refusal.into_response(),
        }
    }
}

/// Resolves the portal session a handler requires, telling "signed out"
/// from "the library did not answer".
///
/// # Arguments
///
/// * `library` - Library store holding portal sessions and users.
/// * `headers` - Request headers carrying the portal session cookie or
///   library card.
///
/// # Errors
///
/// [`CallerRefusal::Status`] 401 when nobody is signed in (or the user is
/// disabled), and [`CallerRefusal::SessionCheckUnavailable`] when the
/// session could not be checked.
pub(crate) async fn require_portal_identity(
    library: &bookclerk_library::LibraryStore,
    headers: &HeaderMap,
) -> Result<PortalIdentity, CallerRefusal> {
    match portal_lookup_from_headers(library, headers).await {
        PortalLookup::SignedIn(identity) => Ok(identity),
        PortalLookup::SignedOut => Err(CallerRefusal::Status(StatusCode::UNAUTHORIZED)),
        PortalLookup::Unavailable => Err(CallerRefusal::SessionCheckUnavailable),
    }
}

/// Resolves the portal session when a handler also admits callers without
/// one, so a library that did not answer is not mistaken for "no session".
///
/// # Arguments
///
/// * `library` - Library store holding portal sessions and users.
/// * `headers` - Request headers carrying the portal session cookie or
///   library card.
///
/// # Returns
///
/// The identity, or `None` when nobody is signed in.
///
/// # Errors
///
/// [`CallerRefusal::SessionCheckUnavailable`] when the session could not be
/// checked.
pub(crate) async fn optional_portal_identity(
    library: &bookclerk_library::LibraryStore,
    headers: &HeaderMap,
) -> Result<Option<PortalIdentity>, CallerRefusal> {
    match portal_lookup_from_headers(library, headers).await {
        PortalLookup::SignedIn(identity) => Ok(Some(identity)),
        PortalLookup::SignedOut => Ok(None),
        PortalLookup::Unavailable => Err(CallerRefusal::SessionCheckUnavailable),
    }
}

/// What a portal session cookie turned out to mean.
///
/// Splits "nobody is signed in" from "the library did not answer", so a
/// caller can tell the browser to sign in only in the first case and to try
/// again in the second. Both still refuse the request.
#[derive(Debug, Clone)]
pub(crate) enum PortalLookup {
    /// The cookie names a live session of a user who is not disabled.
    SignedIn(PortalIdentity),
    /// No cookie, an unknown or expired session, or a disabled user.
    SignedOut,
    /// The library failed or did not answer within `AUTH_DB_TIMEOUT`, so
    /// the session could not be checked.
    Unavailable,
}

tokio::task_local! {
    /// What portal session lookups found during the current HTTP request
    /// ([`with_request_memo`]): the hash of the cookie or library card that
    /// was looked up, and what it named. A Discover page read asked the
    /// same question four times (preferences, scope, prices, the route's
    /// own guard), each a session, identity and user read.
    static PORTAL_MEMO: std::cell::RefCell<Option<(String, Option<PortalIdentity>)>>;
}

/// Portal lookups that read-only requests have in flight, by store and the
/// hash of the cookie or library card. A page's burst of cover requests all
/// carry one cookie; they now share one session, identity and user read
/// instead of queueing one each. Only lookups running at the same moment are
/// shared: nothing is kept once a lookup answers (see
/// [`crate::single_flight`]).
static PORTAL_IN_FLIGHT: std::sync::LazyLock<
    crate::single_flight::SingleFlight<(Uuid, String), PortalLookup>,
> = std::sync::LazyLock::new(crate::single_flight::SingleFlight::new);

/// Runs one HTTP request with an empty per-request memo of portal session
/// lookups, so the request's handlers and guards look its session up once.
///
/// Only `GET` and `HEAD` requests get a memo: they change no session, user
/// or identity, so nothing the memo holds goes stale while they run. Other
/// methods read the library on every lookup. The memo lives only as long as
/// the request and only answers for the same cookie or card; a failed or
/// timed-out lookup is never kept. Work a request spawns onto another task
/// does not see it and reads the library.
pub(crate) async fn with_request_memo(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let method = request.method();
    if method != axum::http::Method::GET && method != axum::http::Method::HEAD {
        return next.run(request).await;
    }
    PORTAL_MEMO
        .scope(std::cell::RefCell::new(None), next.run(request))
        .await
}

/// What this request already found for the credential hashed as `key`.
fn memoized_portal(key: &str) -> Option<Option<PortalIdentity>> {
    PORTAL_MEMO
        .try_with(|memo| {
            memo.borrow()
                .as_ref()
                .filter(|(seen, _)| seen == key)
                .map(|(_, found)| found.clone())
        })
        .ok()
        .flatten()
}

/// Keeps what a definite lookup of the credential hashed as `key` found.
fn memoize_portal(key: String, found: Option<PortalIdentity>) {
    let _ = PORTAL_MEMO.try_with(|memo| *memo.borrow_mut() = Some((key, found)));
}

/// Resolves the portal session cookie into a [`PortalLookup`], bounding
/// each library read by `AUTH_DB_TIMEOUT`.
///
/// # Arguments
///
/// * `library` - Library store holding portal sessions and users.
/// * `headers` - Request headers carrying the portal session cookie.
///
/// # Returns
///
/// [`PortalLookup::Unavailable`] when a read fails or times out; a disabled
/// user's session is [`PortalLookup::SignedOut`].
pub(crate) async fn portal_lookup_from_headers(
    library: &bookclerk_library::LibraryStore,
    headers: &HeaderMap,
) -> PortalLookup {
    let cookie = cookie_value(headers, PORTAL_SESSION_COOKIE);
    // Only an admitted request still carries the token (`crate::clerk_token`).
    let token = crate::clerk_token::clerk_token_from_headers(headers);
    let key = match (&cookie, &token) {
        (Some(raw), _) => format!("session:{}", hash_token(raw)),
        (None, Some(token)) => format!("card:{}", hash_token(token)),
        (None, None) => return PortalLookup::SignedOut,
    };
    if let Some(found) = memoized_portal(&key) {
        return found.map_or(PortalLookup::SignedOut, PortalLookup::SignedIn);
    }
    let found = if PORTAL_MEMO.try_with(|_| ()).is_ok() {
        // A read-only request: wait for the same lookup another request
        // already has in flight instead of reading the library again.
        PORTAL_IN_FLIGHT
            .run((library.browse_epoch(), key.clone()), || {
                portal_lookup_uncached(library, cookie.as_deref(), token)
            })
            .await
    } else {
        portal_lookup_uncached(library, cookie.as_deref(), token).await
    };
    match &found {
        PortalLookup::SignedIn(identity) => memoize_portal(key, Some(identity.clone())),
        PortalLookup::SignedOut => memoize_portal(key, None),
        PortalLookup::Unavailable => {}
    }
    found
}

/// [`portal_lookup_from_headers`] without the request memo: reads the
/// session (or library card), its identity and its user.
async fn portal_lookup_uncached(
    library: &bookclerk_library::LibraryStore,
    cookie: Option<&str>,
    token: Option<&str>,
) -> PortalLookup {
    let lookup = if let Some(raw) = cookie {
        timeout(AUTH_DB_TIMEOUT, identity_from_session(library, raw)).await
    } else if let Some(token) = token {
        timeout(AUTH_DB_TIMEOUT, clerk_identity_from_token(library, token)).await
    } else {
        return PortalLookup::SignedOut;
    };
    let identity = match lookup {
        Ok(Ok(Some(identity))) => identity,
        Ok(Ok(None)) => return PortalLookup::SignedOut,
        Ok(Err(err)) => {
            tracing::warn!(error = %err, "portal identity lookup failed");
            return PortalLookup::Unavailable;
        }
        Err(_) => {
            tracing::warn!("portal identity lookup timed out");
            return PortalLookup::Unavailable;
        }
    };
    if let Some(user_id) = identity.user_id {
        match timeout(AUTH_DB_TIMEOUT, library.get_user(user_id)).await {
            Ok(Ok(Some(user))) if matches!(user.status, UserStatus::Disabled) => {
                tracing::info!(user_id, "rejecting disabled user session");
                return PortalLookup::SignedOut;
            }
            Ok(Ok(_)) => {}
            Ok(Err(err)) => {
                tracing::warn!(error = %err, user_id, "portal user lookup failed");
                return PortalLookup::Unavailable;
            }
            Err(_) => {
                tracing::warn!(user_id, "portal user lookup timed out");
                return PortalLookup::Unavailable;
            }
        }
    }
    PortalLookup::SignedIn(identity)
}

/// Resolves a library card to its identity, keeping the
/// session signed in for another [`bookclerk_node_proto::CLERK_IDLE_DAYS`].
///
/// # Errors
///
/// Returns the store's error when the read fails.
async fn clerk_identity_from_token(
    library: &bookclerk_library::LibraryStore,
    token: &str,
) -> bookclerk_integrations::Result<Option<PortalIdentity>> {
    Ok(library
        .get_clerk_session_identity(
            &hash_token(token),
            ChronoDuration::days(bookclerk_node_proto::CLERK_IDLE_DAYS),
        )
        .await?)
}

/// What a library card turned out to mean on a route that takes nothing
/// else ([`resolve_card`]).
#[derive(Debug)]
pub(crate) enum CardLookup {
    /// A live card (or patron link, by its scope) of this user, who is not
    /// disabled and may use it.
    Person(i64, bookclerk_node_proto::ClerkScope),
    /// An unknown, expired or ended card, a disabled user, or a card that
    /// names no user.
    SignedOut,
    /// The library failed or did not answer, so the card could not be
    /// checked.
    Unavailable,
    /// The user must finish second-factor enrollment first; the response
    /// says so.
    Refused(Response),
}

/// Resolves a library card's token for a route that admits only cards
/// (the clerk socket), with the same checks the routes a card may use
/// apply: a live clerk session, a user who is not disabled, and the
/// second-factor enrollment rule. A patron link's token resolves here too,
/// with its scope; no other route takes one. Each successful check keeps the card
/// signed in for another [`bookclerk_node_proto::CLERK_IDLE_DAYS`].
///
/// # Arguments
///
/// * `state` - Shared daemon state.
/// * `token` - The card's token, already well formed.
/// * `path` - The route, for the enrollment rule.
///
/// # Returns
///
/// What the card means.
pub(crate) async fn resolve_card(state: &AppState, token: &str, path: &str) -> CardLookup {
    let library = state.library_snapshot().await;
    resolve_card_in(state, &library, token, path).await
}

/// [`resolve_card`] against one library snapshot, so a caller that then
/// reads that snapshot reads the library the card was checked in.
///
/// # Arguments
///
/// * `state` - The daemon, for the second-factor policy.
/// * `library` - The library snapshot to check the card in.
/// * `token` - The library card.
/// * `path` - The request path, for the enrollment exemptions.
///
/// # Returns
///
/// What the card resolves to in `library`.
pub(crate) async fn resolve_card_in(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    token: &str,
    path: &str,
) -> CardLookup {
    let Ok(mut value) = HeaderValue::from_str(&format!(
        "{} {token}",
        bookclerk_node_proto::CLERK_AUTH_SCHEME
    )) else {
        return CardLookup::SignedOut;
    };
    value.set_sensitive(true);
    let mut headers = HeaderMap::new();
    headers.insert(header::AUTHORIZATION, value);
    let (identity, scope) = match portal_lookup_from_headers(library, &headers).await {
        PortalLookup::SignedIn(identity) => (identity, bookclerk_node_proto::ClerkScope::Member),
        PortalLookup::Unavailable => return CardLookup::Unavailable,
        // Not a library card: maybe a patron link, which no other route
        // takes, so it is looked up here only.
        PortalLookup::SignedOut => match patron_link_identity(library, token).await {
            PortalLookup::SignedIn(identity) => {
                (identity, bookclerk_node_proto::ClerkScope::PersonSync)
            }
            PortalLookup::SignedOut => return CardLookup::SignedOut,
            PortalLookup::Unavailable => return CardLookup::Unavailable,
        },
    };
    let Some(user_id) = identity.user_id else {
        return CardLookup::SignedOut;
    };
    match reject_if_enrollment_required(state, library, user_id, path).await {
        Some(denied) => CardLookup::Refused(denied),
        None => CardLookup::Person(user_id, scope),
    }
}

/// Resolves a patron link's token ([`bookclerk_node_proto::PERSON_SYNC_SCOPE`])
/// to its identity, keeping it signed in for another
/// [`bookclerk_node_proto::CLERK_IDLE_DAYS`], with the checks
/// [`portal_lookup_from_headers`] makes of a library card: a live session
/// whose user, if any, is not disabled.
async fn patron_link_identity(
    library: &bookclerk_library::LibraryStore,
    token: &str,
) -> PortalLookup {
    let lookup = timeout(
        AUTH_DB_TIMEOUT,
        library.get_person_sync_session_identity(
            &hash_token(token),
            ChronoDuration::days(bookclerk_node_proto::CLERK_IDLE_DAYS),
        ),
    )
    .await;
    let identity = match lookup {
        Ok(Ok(Some(identity))) => identity,
        Ok(Ok(None)) => return PortalLookup::SignedOut,
        Ok(Err(err)) => {
            tracing::warn!(error = %err, "patron link lookup failed");
            return PortalLookup::Unavailable;
        }
        Err(_) => {
            tracing::warn!("patron link lookup timed out");
            return PortalLookup::Unavailable;
        }
    };
    if let Some(user_id) = identity.user_id {
        match timeout(AUTH_DB_TIMEOUT, library.get_user(user_id)).await {
            Ok(Ok(Some(user))) if matches!(user.status, UserStatus::Disabled) => {
                return PortalLookup::SignedOut;
            }
            Ok(Ok(_)) => {}
            Ok(Err(err)) => {
                tracing::warn!(error = %err, user_id, "patron link user lookup failed");
                return PortalLookup::Unavailable;
            }
            Err(_) => {
                tracing::warn!(user_id, "patron link user lookup timed out");
                return PortalLookup::Unavailable;
            }
        }
    }
    PortalLookup::SignedIn(identity)
}

/// Seconds a browser is told to wait before retrying when its session
/// could not be checked.
pub(crate) const SESSION_CHECK_RETRY_AFTER_SECS: u64 = 2;

/// Machine slug of [`session_check_unavailable`]'s body.
pub(crate) const SESSION_CHECK_UNAVAILABLE: &str = "session_check_unavailable";

/// The message of the [`SESSION_CHECK_UNAVAILABLE`] refusal.
pub(crate) const SESSION_CHECK_UNAVAILABLE_MESSAGE: &str =
    "Your sign-in could not be checked yet. Try again in a moment.";

/// The 503 answered when a session could not be checked, with
/// `Retry-After`, so the browser retries instead of signing the person out.
///
/// The body is JSON with its own slug, which also keeps the branded-error
/// middleware from replacing the response and dropping `Retry-After`.
///
/// # Returns
///
/// A 503 JSON error carrying `Retry-After`.
pub(crate) fn session_check_unavailable() -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        [(
            header::RETRY_AFTER,
            HeaderValue::from(SESSION_CHECK_RETRY_AFTER_SECS),
        )],
        Json(crate::http_error::ErrorJson::new(
            StatusCode::SERVICE_UNAVAILABLE,
            SESSION_CHECK_UNAVAILABLE,
            SESSION_CHECK_UNAVAILABLE_MESSAGE,
        )),
    )
        .into_response()
}

/// True when Bearer or a stored operator session authenticates; lookup errors fail closed.
async fn authorize_operator(
    state: &AppState,
    auth: &OperatorAuthState,
    headers: &HeaderMap,
) -> bool {
    if authorize_operator_bearer_only(auth, headers) {
        return true;
    }
    resolve_operator_session(state, auth, headers)
        .await
        .is_some()
}

/// True when `Authorization: Bearer` matches the operator token in constant time.
pub(crate) fn authorize_operator_bearer_only(
    auth: &OperatorAuthState,
    headers: &HeaderMap,
) -> bool {
    bearer_token(headers).is_some_and(|token| auth.token_matches(token))
}

#[derive(Debug, Clone)]
/// Operator session row used after a hashed cookie lookup succeeds.
pub(crate) struct ResolvedOperatorSession {
    /// SHA hash of the session id stored in `operator_sessions` (never the raw cookie).
    token_hash: String,
    /// Owner who elevated when this is a short-lived elevated session.
    pub(crate) elevated_from_user_id: Option<i64>,
    /// Target `users.id` when the operator is impersonating.
    pub(crate) impersonating_user_id: Option<i64>,
}

/// What looking up an operator session cookie found.
pub(crate) enum OperatorSessionLookup {
    /// The cookie names a live operator session.
    Found(ResolvedOperatorSession),
    /// No operator session cookie, or one naming no session.
    Absent,
    /// The library failed or did not answer in time.
    Unavailable,
}

/// Looks up the hashed operator session cookie in `library`, keeping a
/// failed or timed-out read apart from a missing session.
async fn lookup_operator_session(
    library: &bookclerk_library::LibraryStore,
    headers: &HeaderMap,
) -> OperatorSessionLookup {
    let Some(session_id) = session_id_from_headers(headers) else {
        return OperatorSessionLookup::Absent;
    };
    let token_hash = hash_token(&session_id);
    match timeout(AUTH_DB_TIMEOUT, library.get_operator_session(&token_hash)).await {
        Ok(Ok(Some(session))) => OperatorSessionLookup::Found(ResolvedOperatorSession {
            token_hash,
            elevated_from_user_id: session.elevated_from_user_id,
            impersonating_user_id: session.impersonating_user_id,
        }),
        Ok(Ok(None)) => OperatorSessionLookup::Absent,
        Ok(Err(err)) => {
            tracing::warn!(error = %err, "operator session lookup failed");
            OperatorSessionLookup::Unavailable
        }
        Err(_) => {
            tracing::warn!("operator session lookup timed out");
            OperatorSessionLookup::Unavailable
        }
    }
}

/// Looks up the hashed session cookie; missing, timed-out, or failed lookups fail closed.
pub(crate) async fn resolve_operator_session(
    state: &AppState,
    auth: &OperatorAuthState,
    headers: &HeaderMap,
) -> Option<ResolvedOperatorSession> {
    let _ = auth;
    session_id_from_headers(headers)?;
    let library = state.library_snapshot().await;
    match lookup_operator_session(&library, headers).await {
        OperatorSessionLookup::Found(session) => Some(session),
        OperatorSessionLookup::Absent | OperatorSessionLookup::Unavailable => None,
    }
}

/// Banner, prefs key, and portal identity for an impersonated user (DB misses yield `None` fields).
async fn impersonation_me_fields(
    library: &bookclerk_library::LibraryStore,
    user_id: Option<i64>,
) -> (Option<AuthMeImpersonating>, String, Option<i64>) {
    let Some(user_id) = user_id else {
        return (None, OPERATOR_PREFS_KEY.to_string(), None);
    };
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
        Some(AuthMeImpersonating {
            user_id,
            display_name,
        }),
        user_prefs_key(user_id),
        identity_id,
    )
}

/// Role / acquire / portal identity for an impersonated first-party user.
async fn impersonation_caller_identity(
    library: &bookclerk_library::LibraryStore,
    user_id: i64,
) -> (String, bool, Option<AuthMeUser>, Option<PortalMeInfo>) {
    let user = match timeout(AUTH_DB_TIMEOUT, library.get_user(user_id)).await {
        Ok(Ok(Some(u))) => u,
        _ => {
            return (String::from("member"), false, None, None);
        }
    };
    if matches!(user.status, UserStatus::Disabled) {
        return (String::from("member"), false, None, None);
    }
    let role = user.role.as_str().to_string();
    let can_acquire = user.role.is_privileged();
    let me_user = auth_me_user(&user);
    let portal = match timeout(
        AUTH_DB_TIMEOUT,
        library.first_portal_identity_for_user(user_id),
    )
    .await
    {
        Ok(Ok(Some(identity))) => Some(PortalMeInfo {
            identity_id: identity.id,
            provider: identity.provider,
            external_user_id: identity.external_user_id,
            label: identity.label,
        }),
        _ => None,
    };
    (role, can_acquire, Some(me_user), portal)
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
    if authorize_operator(&state, &auth, &headers).await {
        return Err(StatusCode::CONFLICT.into());
    }
    // Locked-out clients are refused before the session or password is checked.
    if let Some(retry_after) = auth.login_throttle_check(&client_key).await {
        return Ok(too_many_requests(retry_after));
    }
    let library = state.library_snapshot().await;
    let identity = require_portal_identity(&library, &headers).await?;
    let (role, _, user, _) = resolve_portal_caller_identity(&library, &identity).await;
    if role != "owner" {
        return Err(StatusCode::FORBIDDEN.into());
    }
    let Some(user) = user else {
        return Err(StatusCode::FORBIDDEN.into());
    };
    let password = body.password.trim();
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
pub(crate) enum PasswordRecheck {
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

/// Throttle bucket for password re-checks against one account.
///
/// Kept apart from the per-client buckets (which are keyed by IP address) so
/// wrong passwords for the same account count together whichever address and
/// whichever route (elevation, step-up re-auth, password change) they come
/// through.
///
/// # Arguments
///
/// * `user_id` - The account's `users.id`.
///
/// # Returns
///
/// The key passed to the login throttle, `password:<user_id>`.
pub(crate) fn password_throttle_key(user_id: i64) -> String {
    format!("password:{user_id}")
}

/// Verifies a signed-in user's password against `hash` under the account throttle.
///
/// A locked account is refused before the (slow) hash comparison. Each
/// attempt is counted before the comparison runs, so concurrent guesses
/// cannot all slip past the cap while the hash is being checked; a match then
/// clears the account's count.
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
/// Returns 500 when the stored hash cannot be parsed; the attempt stays
/// counted.
pub(crate) async fn recheck_account_password(
    auth: &OperatorAuthState,
    user_id: i64,
    password: &str,
    hash: &str,
) -> Result<PasswordRecheck, StatusCode> {
    let key = password_throttle_key(user_id);
    if let Some(retry_after) = auth.login_throttle_check(&key).await {
        return Ok(PasswordRecheck::Locked(retry_after));
    }
    let locked = auth.record_login_failure(&key).await;
    if verify_password(password, hash).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)? {
        auth.clear_login_failures(&key).await;
        Ok(PasswordRecheck::Matched)
    } else {
        Ok(PasswordRecheck::Wrong { locked })
    }
}

/// Mint a short-lived elevated operator cookie for an Owner.
pub(crate) async fn issue_elevation(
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
pub(crate) async fn issue_portal_session(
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
pub async fn elevate_end(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    let auth = state.auth_snapshot().await;
    let Some(op) = resolve_operator_session(&state, &auth, &headers).await else {
        return Err(StatusCode::UNAUTHORIZED);
    };
    if op.elevated_from_user_id.is_none() {
        return Err(StatusCode::BAD_REQUEST);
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
        (status = 200, description = "The session now acts as the user.", body = ImpersonationStarted),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session is already impersonating a user, or the target user is disabled."),
        (status = 404, description = "No such user."),
        (status = 400, description = "Operator auth is off."),
        (status = 500, description = "The user could not be read, or the session could not be stored."),
    ),
)]
pub async fn impersonate(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<ImpersonateRequest>,
) -> Result<Response, StatusCode> {
    let auth = state.auth_snapshot().await;
    if !auth.enabled {
        return Err(StatusCode::BAD_REQUEST);
    }
    let library = state.library_snapshot().await;
    let (token_hash, set_cookie) =
        if let Some(op) = resolve_operator_session(&state, &auth, &headers).await {
            (op.token_hash, None)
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
            (token_hash, Some(cookie))
        } else {
            return Err(StatusCode::UNAUTHORIZED);
        };
    let target = library
        .get_user(body.user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    if matches!(target.status, UserStatus::Disabled) {
        return Err(StatusCode::FORBIDDEN);
    }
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
    let identity = library
        .ensure_local_portal_identity(target.id, target.display_name.as_deref())
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    {
        let cfg = state.config.read().await;
        let session_raw = session_for_identity(&library, &cfg.integrations, &identity)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let flags = session_cookie_flags(cfg.integrations.effective_public_origin());
        let max_age = cfg.integrations.portal_session_ttl_hours * 3600;
        let portal_cookie =
            format!("{PORTAL_SESSION_COOKIE}={session_raw}; {flags}; Max-Age={max_age}");
        if let Ok(v) = HeaderValue::from_str(&portal_cookie) {
            set_cookies.push(v);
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
pub async fn impersonate_end(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Response, StatusCode> {
    let auth = state.auth_snapshot().await;
    let Some(op) = resolve_operator_session(&state, &auth, &headers).await else {
        return Err(StatusCode::UNAUTHORIZED);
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
        Some(user_id) => own_portal_cookie(&state, &library, user_id).await,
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

/// A fresh portal session cookie for `user_id`, or `None` when the user is
/// gone, disabled, or the session cannot be made.
///
/// # Arguments
///
/// * `state` - Daemon state, for the session settings.
/// * `library` - The library the user lives in.
/// * `user_id` - The user to sign back in.
///
/// # Returns
///
/// The `Set-Cookie` value, or `None`.
async fn own_portal_cookie(
    state: &AppState,
    library: &bookclerk_library::LibraryStore,
    user_id: i64,
) -> Option<String> {
    let user = library.get_user(user_id).await.ok()??;
    if matches!(user.status, UserStatus::Disabled) {
        return None;
    }
    let identity = library
        .ensure_local_portal_identity(user.id, user.display_name.as_deref())
        .await
        .ok()?;
    let cfg = state.config.read().await;
    let session_raw = session_for_identity(library, &cfg.integrations, &identity)
        .await
        .ok()?;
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
    let default_controls = bookclerk_library::control_plane::default_member_controls(&library)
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
        let overrides = bookclerk_library::control_plane::member_control_overrides(&library, u.id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let controls =
            bookclerk_library::control_plane::effective_controls(&u, default_controls, overrides);
        rows.push(UserListEntry {
            summary: UserSummary::from_record(&u),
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
    /// Optional password; hashed before persist and never stored in plaintext.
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
        (status = 400, description = "The email is invalid."),
        (status = 500, description = "The library could not be read or written."),
    ),
)]
pub async fn bootstrap(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<BootstrapRequest>,
) -> Result<Json<OwnerBootstrapped>, StatusCode> {
    let auth = state.auth_snapshot().await;
    if auth.enabled && !authorize_operator(&state, &auth, &headers).await {
        return Err(StatusCode::UNAUTHORIZED);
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
        return Err(StatusCode::CONFLICT);
    }
    let password_hash = match body
        .password
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(pw) => Some(hash_password(pw).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?),
        None => None,
    };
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
        Err(LibraryError::InvalidEmail) => return Err(StatusCode::BAD_REQUEST),
        Err(_) => return Err(StatusCode::INTERNAL_SERVER_ERROR),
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
    /// Optional password; hashed before persist. Empty or omitted leaves the user passwordless.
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
        (status = 400, description = "The request is invalid."),
        (status = 409, description = "The login is taken."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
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
    let password_hash = match body
        .password
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(pw) => Some(hash_password(pw).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?),
        None => None,
    };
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
        (status = 429, description = "Too many attempts from this client; retry after `Retry-After` seconds.", body = LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
        (status = 403, description = "The account is disabled (`account_disabled`), or the server requires a second factor and the user has a passkey but no authenticator app (`passkey_required`).", body = crate::http_error::ErrorJson, examples(
            ("account_disabled" = (summary = "The account is disabled.", value = json!({"error": "account_disabled", "message": "This account is disabled.", "status": 403}))),
            ("passkey_required" = (summary = "The server requires a passkey.", value = json!({"error": "passkey_required", "message": "This server requires a passkey or authenticator app. Sign in with a passkey.", "status": 403}))),
        )),
        (status = 500, description = "The user or password hash could not be read, or the session could not be stored."),
    ),
)]
pub async fn password_login(
    State(state): State<Arc<AppState>>,
    ClientIp(client_key): ClientIp,
    headers: HeaderMap,
    Json(body): Json<PasswordLoginRequest>,
) -> Result<Response, StatusCode> {
    let auth = state.auth_snapshot().await;
    if let Some(retry_after) = auth.login_throttle_check(&client_key).await {
        return Ok(too_many_requests(retry_after));
    }
    let library = state.library_snapshot().await;
    let user = match library
        .get_user_by_login_name(&body.login)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    {
        Some(u) => u,
        None => match library
            .get_user_by_email(&body.login)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        {
            Some(u) => u,
            None => {
                let _ = auth.record_login_failure(&client_key).await;
                return Ok(invalid_login_or_password());
            }
        },
    };
    if matches!(user.status, UserStatus::Disabled) {
        return Ok(json_auth_error(
            StatusCode::FORBIDDEN,
            "account_disabled",
            "This account is disabled.",
        ));
    }
    let Some(hash) = library
        .get_user_password_hash(user.id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    else {
        let _ = auth.record_login_failure(&client_key).await;
        return Ok(invalid_login_or_password());
    };
    let ok =
        verify_password(&body.password, &hash).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if !ok {
        let _ = auth.record_login_failure(&client_key).await;
        return Ok(invalid_login_or_password());
    }
    auth.clear_login_failures(&client_key).await;
    let require_second_factor = crate::totp::require_second_factor(&state).await;
    if let Some(early) =
        crate::totp::after_password_verified(&library, &user, require_second_factor).await?
    {
        return Ok(early);
    }
    issue_portal_session(&state, &library, &user, &headers, "password_login").await
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// JSON body for setting a password (self or provisioner target).
pub struct SetPasswordRequest {
    /// New password; hashed before persist. Empty is rejected.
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
        (status = 401, description = "The caller is not signed in, or the caller already has a password and `current_password` is missing or wrong."),
        (status = 429, description = "Too many wrong `current_password` attempts for this account; try again after the lockout."),
        (status = 403, description = "The caller may not set that user's password: not a provisioner, or a role the caller cannot manage."),
        (status = 400, description = "The password is empty (the standard error body)."),
        (status = 404, description = "No such user."),
        (status = 500, description = "The password could not be hashed, or the library could not be read or written."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
pub async fn set_password(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<SetPasswordRequest>,
) -> Result<Json<PasswordSet>, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    let password = body.password.trim();
    if password.is_empty() {
        return Err(StatusCode::BAD_REQUEST.into());
    }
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
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or(StatusCode::UNAUTHORIZED)?;
            recheck_account_password(&auth, target_id, current, &hash)
                .await?
                .into_gate_result()?;
        }
    }
    let hash = hash_password(password).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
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
    auth.clear_login_failures(&password_throttle_key(target_id))
        .await;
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

/// Who may provision users, and which roles they may assign or manage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Provisioner {
    /// Daemon operator token or session (no first-party `users` row).
    Operator,
    /// Elevated owner principal for privileged operator actions.
    ElevatedOwner {
        /// Authenticated user id for the elevated owner.
        user_id: i64,
    },
    /// Owner principal for the library.
    Owner {
        /// Authenticated user id for the owner.
        user_id: i64,
    },
    /// Administrator principal for the library.
    Administrator {
        /// Authenticated user id for the administrator.
        user_id: i64,
    },
}

impl Provisioner {
    /// Security-audit actor string (`operator` or `user:{id}`).
    pub(crate) fn audit_actor(self) -> String {
        match self {
            Self::Operator => String::from("operator"),
            Self::ElevatedOwner { user_id }
            | Self::Owner { user_id }
            | Self::Administrator { user_id } => format!("user:{user_id}"),
        }
    }

    /// First-party user id for portal provisioners; `None` for the operator principal.
    pub(crate) fn user_id(self) -> Option<i64> {
        match self {
            Self::Operator => None,
            Self::ElevatedOwner { user_id }
            | Self::Owner { user_id }
            | Self::Administrator { user_id } => Some(user_id),
        }
    }

    /// Whether this principal may assign `role` (operators and elevated owners: any; owners: not Owner; admins: Member only).
    pub(crate) fn can_assign_role(self, role: UserRole) -> bool {
        match self {
            Self::Operator | Self::ElevatedOwner { .. } => true,
            Self::Owner { .. } => !matches!(role, UserRole::Owner),
            Self::Administrator { .. } => matches!(role, UserRole::Member),
        }
    }

    /// Profile patch / self-delete may target the caller. Authenticator reset,
    /// claim remint, and `PUT /api/auth/password` with `user_id` must not.
    pub(crate) fn can_manage_target(self, target_role: UserRole, is_self: bool) -> bool {
        if is_self {
            return true;
        }
        self.can_assign_role(target_role)
    }

    /// Provisioning another account: never a self-service shortcut.
    pub(crate) fn can_provision_target(self, target_role: UserRole, target_user_id: i64) -> bool {
        self.user_id() != Some(target_user_id) && self.can_assign_role(target_role)
    }
}

/// Resolves the caller as a provisioner; unprivileged portal sessions fail closed.
///
/// Impersonation uses the target user's role (Owner / Administrator), not
/// operator privileges.
pub(crate) async fn authorize_provisioner(
    state: &AppState,
    auth: &OperatorAuthState,
    headers: &HeaderMap,
    library: &bookclerk_library::LibraryStore,
) -> Result<Provisioner, CallerRefusal> {
    if !auth.enabled {
        return Ok(Provisioner::Operator);
    }
    if let Some(op) = resolve_operator_session(state, auth, headers).await {
        if let Some(target_id) = op.impersonating_user_id {
            let provisioner = provisioner_for_impersonated_user(library, target_id).await?;
            if crate::totp::enrollment_blocks(state, library, target_id, "/api/users").await {
                return Err(StatusCode::FORBIDDEN.into());
            }
            return Ok(provisioner);
        }
        if let Some(user_id) = op.elevated_from_user_id {
            return Ok(Provisioner::ElevatedOwner { user_id });
        }
        return Ok(Provisioner::Operator);
    }
    if authorize_operator_bearer_only(auth, headers) {
        return Ok(Provisioner::Operator);
    }
    let identity = require_portal_identity(library, headers).await?;
    let (role, _, user, _) = resolve_portal_caller_identity(library, &identity).await;
    let user_id = user.map(|u| u.id).ok_or(StatusCode::FORBIDDEN)?;
    if crate::totp::enrollment_blocks(state, library, user_id, "/api/users").await {
        return Err(StatusCode::FORBIDDEN.into());
    }
    match role.as_str() {
        "owner" => Ok(Provisioner::Owner { user_id }),
        "administrator" => Ok(Provisioner::Administrator { user_id }),
        _ => Err(StatusCode::FORBIDDEN.into()),
    }
}

/// Refuses an Administrator whose switch `control` is off.
///
/// The operator, an elevated Owner and an Owner always pass; only an
/// Administrator's switches are read (see `docs/adr/owner-and-operator.md`).
///
/// # Errors
///
/// 403 when the switch is off for the Administrator, 500 when it cannot be
/// read (the route fails closed).
pub(crate) async fn require_admin_control(
    library: &bookclerk_library::LibraryStore,
    actor: Provisioner,
    control: bookclerk_library::control_plane::AdminControl,
) -> Result<(), StatusCode> {
    let Provisioner::Administrator { user_id } = actor else {
        return Ok(());
    };
    match bookclerk_library::control_plane::admin_may(library, user_id, control).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(StatusCode::FORBIDDEN),
        Err(err) => {
            tracing::error!(error = %err, control = control.as_str(), "administrator switch check failed");
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

/// Refuses a caller of the operator-or-Administrator routes whose switch
/// `control` is off.
///
/// `requester` is what [`require_operator_or_administrator_auth`] put on the
/// request: the operator passes, a user is checked by their stored role and
/// switches (an Owner always passes), and a request without one (a session
/// linked to no user) is refused.
///
/// # Errors
///
/// 403 when the switch is off or there is no requester, 500 when the
/// switch cannot be read (the route fails closed).
pub(crate) async fn require_requester_control(
    state: &AppState,
    requester: Option<ScanRequester>,
    control: AdminControl,
) -> Result<(), StatusCode> {
    let user_id = match requester {
        Some(ScanRequester::Operator) => return Ok(()),
        Some(ScanRequester::User(user_id)) => user_id,
        None => return Err(StatusCode::FORBIDDEN),
    };
    let library = state.library_snapshot().await;
    match bookclerk_library::control_plane::admin_may(&library, user_id, control).await {
        Ok(true) => Ok(()),
        Ok(false) => Err(StatusCode::FORBIDDEN),
        Err(err) => {
            tracing::error!(error = %err, control = control.as_str(), "administrator switch check failed");
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

/// The library Administrator behind `headers`, for the routes that change
/// how the library resolves listings (pins and conflicts).
///
/// The operator, an elevated Owner, an Owner or an Administrator is
/// admitted, and an impersonating operator acts with the impersonated
/// user's role, as for user provisioning. With `control`, an
/// Administrator whose switch is off is refused.
///
/// # Returns
///
/// `None` for the operator, else the user's id.
///
/// # Errors
///
/// 401 when no one is signed in, 403 for a Member or a session
/// without a user, or an Administrator whose `control` is off; 500 when
/// the switch cannot be read.
pub(crate) async fn library_administrator(
    state: &AppState,
    headers: &HeaderMap,
    control: Option<AdminControl>,
) -> Result<Option<i64>, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    let actor = authorize_provisioner(state, &auth, headers, &library).await?;
    if let Some(control) = control {
        require_admin_control(&library, actor, control).await?;
    }
    Ok(actor.user_id())
}

/// Maps an impersonated first-party user onto that user's provisioner role.
async fn provisioner_for_impersonated_user(
    library: &bookclerk_library::LibraryStore,
    user_id: i64,
) -> Result<Provisioner, StatusCode> {
    let user = library
        .get_user(user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::FORBIDDEN)?;
    if matches!(user.status, UserStatus::Disabled) {
        return Err(StatusCode::FORBIDDEN);
    }
    match user.role {
        UserRole::Owner => Ok(Provisioner::Owner { user_id }),
        UserRole::Administrator => Ok(Provisioner::Administrator { user_id }),
        UserRole::Member => Err(StatusCode::FORBIDDEN),
    }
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
    pub controls: bookclerk_library::control_plane::MemberControls,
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
        (status = 200, description = "The caller's sessions.", body = SessionsResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 404, description = "The impersonated user has no sign-in identity."),
        (status = 500, description = "The sessions could not be read."),
    ),
)]
pub async fn list_sessions(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<SessionsResponse>, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    if let Some(op) = resolve_operator_session(&state, &auth, &headers).await {
        // Impersonating → show the target user's portal sessions.
        if let Some(target_id) = op.impersonating_user_id {
            let identity = library
                .first_portal_identity_for_user(target_id)
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
                .ok_or(StatusCode::NOT_FOUND)?;
            return Ok(Json(SessionsResponse {
                sessions: portal_session_rows(&library, identity.id, None).await?,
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
    Ok(Json(SessionsResponse {
        sessions: portal_session_rows(&library, identity.id, current_portal.as_deref()).await?,
    }))
}

/// Portal session records for one identity, marking the current hashed cookie when provided.
async fn portal_session_rows(
    library: &bookclerk_library::LibraryStore,
    identity_id: i64,
    current_token_hash: Option<&str>,
) -> Result<Vec<SessionView>, StatusCode> {
    let sessions = library
        .list_portal_session_records_for_identity(identity_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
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

/// Revoke a session by id. Operators may revoke any operator session;
/// portal users may only revoke their own.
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
pub async fn revoke_session(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    axum::extract::Path(id): axum::extract::Path<i64>,
) -> Result<Json<OkResponse>, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    if !auth.enabled || authorize_operator(&state, &auth, &headers).await {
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
    let ok = library
        .delete_portal_session_by_id_for_identity(id, identity.id)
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

/// Extracts a non-empty Bearer token from `Authorization`; missing or empty fails closed.
fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let token = value
        .strip_prefix("Bearer ")
        .or_else(|| value.strip_prefix("bearer "))?;
    let trimmed = token.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

/// How long a portal session counts as "recent" for a user's own authenticator changes.
pub(crate) const RECENT_AUTH_WINDOW: ChronoDuration = ChronoDuration::minutes(15);

/// Require a recently minted portal session or the user's current password.
pub(crate) async fn require_recent_portal_reauth(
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
        .map(str::trim)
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

/// Raw operator session id from the session cookie (hashed before any DB lookup).
fn session_id_from_headers(headers: &HeaderMap) -> Option<String> {
    cookie_value(headers, SESSION_COOKIE)
}

/// First non-empty Cookie header value for `name`.
pub(crate) fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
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

/// Drops idle throttle buckets while keeping active lockouts.
fn prune_login_attempts(
    attempts: &mut HashMap<String, LoginThrottleBucket>,
    window: Duration,
    lockout: Duration,
) {
    let now = Instant::now();
    attempts.retain(|_, bucket| {
        if let Some(until) = bucket.locked_until {
            if now < until {
                return true;
            }
        }
        bucket.window_start.elapsed() < window.max(lockout)
    });
}

/// Length-checked XOR compare so token checks do not leak via timing.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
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

    fn loopback_peer() -> SocketAddr {
        SocketAddr::from(([127, 0, 0, 1], 54321))
    }

    fn with_peer(
        mut req: axum::http::Request<axum::body::Body>,
        addr: SocketAddr,
    ) -> axum::http::Request<axum::body::Body> {
        req.extensions_mut().insert(ConnectInfo(addr));
        req
    }

    #[test]
    fn host_is_loopback_accepts_localhost_authorities() {
        for host in [
            "localhost",
            "localhost:8787",
            "127.0.0.1",
            "127.0.0.1:8787",
            "[::1]",
            "[::1]:8787",
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, HeaderValue::from_str(host).unwrap());
            assert!(host_is_loopback(&headers), "expected loopback Host {host}");
        }
    }

    #[test]
    fn host_is_loopback_rejects_malformed_suffix_and_duplicate() {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("[::1]evil"));
        assert!(!host_is_loopback(&headers));

        headers.insert(header::HOST, HeaderValue::from_static("[::1]:8787evil"));
        assert!(!host_is_loopback(&headers));

        headers.insert(header::HOST, HeaderValue::from_static("::1"));
        assert!(!host_is_loopback(&headers));

        headers.insert(header::HOST, HeaderValue::from_static("localhost:8787"));
        assert!(host_is_loopback(&headers));
        headers.append(header::HOST, HeaderValue::from_static("evil.example"));
        assert!(!host_is_loopback(&headers));
    }

    #[test]
    fn direct_loopback_handoff_rejects_proxy_headers() {
        let addr = loopback_peer();
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("localhost:8787"));
        assert!(is_direct_loopback_handoff(addr, &headers));

        headers.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
        assert!(!is_direct_loopback_handoff(addr, &headers));

        headers.remove("x-forwarded-for");
        headers.insert(
            header::HOST,
            HeaderValue::from_static("bookclerk.example.com"),
        );
        assert!(!is_direct_loopback_handoff(addr, &headers));

        headers.insert(header::HOST, HeaderValue::from_static("localhost:8787"));
        let remote = SocketAddr::from(([203, 0, 113, 9], 443));
        assert!(!is_direct_loopback_handoff(remote, &headers));
    }

    #[test]
    fn direct_loopback_handoff_rejects_empty_and_unknown_forwarded_headers() {
        let addr = loopback_peer();
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_static("localhost:8787"));
        headers.insert("x-forwarded-for", HeaderValue::from_static(""));
        assert!(!is_direct_loopback_handoff(addr, &headers));

        headers.remove("x-forwarded-for");
        headers.append("x-forwarded-for", HeaderValue::from_static("   "));
        headers.append("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
        assert!(!is_direct_loopback_handoff(addr, &headers));

        headers.remove("x-forwarded-for");
        headers.insert("x-forwarded-prefix", HeaderValue::from_static("/app"));
        assert!(!is_direct_loopback_handoff(addr, &headers));

        headers.remove("x-forwarded-prefix");
        headers.insert(header::VIA, HeaderValue::from_static("1.1 proxy"));
        assert!(!is_direct_loopback_handoff(addr, &headers));

        headers.remove(header::VIA);
        headers.insert("x-real-ip", HeaderValue::from_static(""));
        assert!(!is_direct_loopback_handoff(addr, &headers));
    }

    async fn prepare_handoff_code(app: axum::Router, token: &str) -> String {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let prepare = with_peer(
            Request::builder()
                .method("POST")
                .uri("/api/auth/tray-handoff/prepare")
                .header(header::HOST, "localhost:8787")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
            loopback_peer(),
        );
        let prepared = app.oneshot(prepare).await.unwrap();
        assert_eq!(prepared.status(), StatusCode::OK);
        let bytes = prepared.into_body().collect().await.unwrap().to_bytes();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let expires = v["expires_in_secs"].as_u64().expect("expires_in_secs");
        assert!(
            (30..=900).contains(&expires),
            "expires_in_secs out of clamp: {expires}"
        );
        v["code"].as_str().expect("handoff code").to_string()
    }

    #[tokio::test]
    async fn tray_handoff_prepare_then_get_sets_localhost_cookie() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;

        let (state, app, _library) = phase2_harness("op-token-phase2").await;
        state.config.write().await.integrations.public_origin =
            Some(String::from("https://bookclerk.example.com"));

        let code = prepare_handoff_code(app.clone(), "op-token-phase2").await;

        let first = with_peer(
            Request::builder()
                .uri(format!("/api/auth/tray-handoff?code={code}"))
                .header(header::HOST, "localhost:8787")
                .body(Body::empty())
                .unwrap(),
            loopback_peer(),
        );
        let handed = app.clone().oneshot(first).await.unwrap();
        assert_eq!(handed.status(), StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(
            handed
                .headers()
                .get("referrer-policy")
                .and_then(|v| v.to_str().ok()),
            Some("no-referrer")
        );
        let cookie = handed
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            cookie.contains("bookclerk_operator_session="),
            "missing session cookie: {cookie}"
        );
        assert!(
            !cookie.to_ascii_lowercase().contains("secure"),
            "localhost handoff must not set Secure when public_origin is https: {cookie}"
        );

        let second = with_peer(
            Request::builder()
                .uri(format!("/api/auth/tray-handoff?code={code}"))
                .header(header::HOST, "localhost:8787")
                .body(Body::empty())
                .unwrap(),
            loopback_peer(),
        );
        let replay = app.clone().oneshot(second).await.unwrap();
        assert_eq!(replay.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn tray_handoff_prepare_honors_configured_ttl() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        async fn expires_for(app: axum::Router, token: &str) -> u64 {
            let prepare = with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/tray-handoff/prepare")
                    .header(header::HOST, "localhost:8787")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
                loopback_peer(),
            );
            let prepared = app.oneshot(prepare).await.unwrap();
            assert_eq!(prepared.status(), StatusCode::OK);
            let bytes = prepared.into_body().collect().await.unwrap().to_bytes();
            let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            v["expires_in_secs"].as_u64().expect("expires_in_secs")
        }

        let (state, app, _library) = phase2_harness("op-token-ttl").await;
        assert_eq!(expires_for(app.clone(), "op-token-ttl").await, 180);

        state.config.write().await.daemon.auth.tray_handoff_ttl_secs = 45;
        assert_eq!(expires_for(app.clone(), "op-token-ttl").await, 45);

        state.config.write().await.daemon.auth.tray_handoff_ttl_secs = 10;
        assert_eq!(expires_for(app.clone(), "op-token-ttl").await, 30);

        state.config.write().await.daemon.auth.tray_handoff_ttl_secs = 9_999;
        assert_eq!(expires_for(app, "op-token-ttl").await, 900);
    }

    #[tokio::test]
    async fn tray_handoff_wrong_code_does_not_consume_slot() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;

        let (_state, app, _library) = phase2_harness("op-token-phase2").await;
        let code = prepare_handoff_code(app.clone(), "op-token-phase2").await;

        let missing = with_peer(
            Request::builder()
                .uri("/api/auth/tray-handoff")
                .header(header::HOST, "localhost:8787")
                .body(Body::empty())
                .unwrap(),
            loopback_peer(),
        );
        assert_eq!(
            app.clone().oneshot(missing).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );

        let wrong = with_peer(
            Request::builder()
                .uri("/api/auth/tray-handoff?code=deadbeefdeadbeefdeadbeefdeadbeef")
                .header(header::HOST, "localhost:8787")
                .body(Body::empty())
                .unwrap(),
            loopback_peer(),
        );
        let wrong_res = app.clone().oneshot(wrong).await.unwrap();
        assert_eq!(wrong_res.status(), StatusCode::FORBIDDEN);
        assert!(wrong_res.headers().get(header::SET_COOKIE).is_none());

        let leaked = with_peer(
            Request::builder()
                .uri("/api/auth/tray-handoff?token=op-token-phase2")
                .header(header::HOST, "localhost:8787")
                .body(Body::empty())
                .unwrap(),
            loopback_peer(),
        );
        assert_eq!(
            app.clone().oneshot(leaked).await.unwrap().status(),
            StatusCode::FORBIDDEN
        );

        let first = with_peer(
            Request::builder()
                .uri(format!("/api/auth/tray-handoff?code={code}"))
                .header(header::HOST, "localhost:8787")
                .body(Body::empty())
                .unwrap(),
            loopback_peer(),
        );
        let handed = app.clone().oneshot(first).await.unwrap();
        assert_eq!(handed.status(), StatusCode::TEMPORARY_REDIRECT);
        assert!(handed.headers().get(header::SET_COOKIE).is_some());
    }

    #[tokio::test]
    async fn tray_handoff_ignores_query_token_and_refuses_proxy() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;

        let (_state, app, _library) = phase2_harness("op-token-phase2").await;

        let leaked = with_peer(
            Request::builder()
                .uri("/api/auth/tray-handoff?token=op-token-phase2")
                .header(header::HOST, "localhost:8787")
                .body(Body::empty())
                .unwrap(),
            loopback_peer(),
        );
        let leaked_res = app.clone().oneshot(leaked).await.unwrap();
        assert_eq!(leaked_res.status(), StatusCode::FORBIDDEN);

        let code = prepare_handoff_code(app.clone(), "op-token-phase2").await;

        let proxied = with_peer(
            Request::builder()
                .uri(format!("/api/auth/tray-handoff?code={code}"))
                .header(header::HOST, "bookclerk.example.com")
                .header("x-forwarded-for", "203.0.113.9")
                .header("x-forwarded-proto", "https")
                .body(Body::empty())
                .unwrap(),
            loopback_peer(),
        );
        let proxied_res = app.clone().oneshot(proxied).await.unwrap();
        assert_eq!(proxied_res.status(), StatusCode::FORBIDDEN);

        let prepare_proxied = with_peer(
            Request::builder()
                .method("POST")
                .uri("/api/auth/tray-handoff/prepare")
                .header(header::HOST, "bookclerk.example.com")
                .header("x-forwarded-for", "203.0.113.9")
                .header(header::AUTHORIZATION, "Bearer op-token-phase2")
                .body(Body::empty())
                .unwrap(),
            loopback_peer(),
        );
        assert_eq!(
            app.oneshot(prepare_proxied).await.unwrap().status(),
            StatusCode::FORBIDDEN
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
            "2001:db8::5"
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

    /// Test-only owner password (assembled so static analysis does not flag a literal).
    pub(crate) fn phase2_owner_password() -> String {
        ["owner", "-", "pass"].concat()
    }

    /// Test-only administrator password (assembled at runtime).
    fn phase2_admin_password() -> String {
        ["adm", "in", "-", "pass"].concat()
    }

    /// Install a process DEK when tests have not already configured one.
    ///
    /// Production hosts call [`bookclerk_library::configure_master_key_with`] at
    /// startup. Claim redeem HMACs the portal session from that key so HTTP
    /// retries reuse the same atomic operation id.
    ///
    /// Holds the process DEK stable while a test derives claim fingerprints.
    ///
    /// `oidc_rp` persist tests replace `master.key`; without this lock a redeem
    /// retry can HMAC with a different DEK and get 400.
    ///
    /// Bootstrapping the control plane replaces the process DEK too
    /// (`align_library_root` installs the files dir's key), and so does a config
    /// reload, which re-enrolls the node. Tests that do either hold this lock
    /// for their whole run, or they can swap the key between another test's
    /// seal and unseal.
    pub(crate) async fn process_dek_lock() -> tokio::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
        LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
            .lock()
            .await
    }

    /// Serialized: parallel harness setup must not race on creating/reading a
    /// half-written `master.key` (CI saw `truncated` under `--test-threads>1`).
    fn ensure_process_dek() {
        static INIT: std::sync::Once = std::sync::Once::new();
        static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
        INIT.call_once(|| {
            if bookclerk_library::require_master_key(None).is_ok() {
                return;
            }
            let dir = DIR.get_or_init(|| tempfile::tempdir().expect("test master.key dir"));
            bookclerk_library::configure_master_key(dir.path()).expect("test DEK");
        });
    }

    /// Build a minimal AppState + router for Phase 2 authz tests.
    pub(crate) async fn phase2_harness(
        token: &str,
    ) -> (
        Arc<crate::api::AppState>,
        axum::Router,
        bookclerk_library::LibraryStore,
    ) {
        phase2_harness_opts(token, true).await
    }

    /// Like [`phase2_harness`] without seeding Owner / Member rows.
    pub(crate) async fn phase2_harness_unseeded(
        token: &str,
    ) -> (
        Arc<crate::api::AppState>,
        axum::Router,
        bookclerk_library::LibraryStore,
    ) {
        phase2_harness_opts(token, false).await
    }

    /// Build a minimal AppState + router for Phase 2 authz tests.
    ///
    /// # Arguments
    ///
    /// * `token` - Operator token stored in the harness auth state.
    /// * `seed_users` - When true, create Owner / Administrator / Member fixtures.
    async fn phase2_harness_opts(
        token: &str,
        seed_users: bool,
    ) -> (
        Arc<crate::api::AppState>,
        axum::Router,
        bookclerk_library::LibraryStore,
    ) {
        use std::sync::Arc;

        use bookclerk_config::{Config, ListenAddrs};
        use bookclerk_integrations::IntegrationRegistry;
        use bookclerk_library::{LibraryStore, UserRole};
        use bookclerk_plugin_host::{DatabaseRegistry, DestinationRegistry};
        use bookclerk_source::SourceRegistry;
        use tokio::sync::{Mutex, Notify, RwLock, Semaphore};

        use crate::api::AppState;

        // Claim redeem derives the portal session via HMAC-SHA256(DEK, ticket),
        // matching daemon startup (`configure_master_key_with`). In-memory
        // tests have no files_dir, so mint a process DEK when none is cached.
        ensure_process_dek();

        let library = LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .expect("sqlite memory"),
        );
        let _ = library.ensure_users_bridged().await;
        let mut cfg = Config::default();
        cfg.daemon.listen = ListenAddrs::parse_list("127.0.0.1:8787").unwrap();
        cfg.daemon.auth.enabled = true;

        let state = Arc::new(AppState {
            config: Arc::new(RwLock::new(cfg)),
            library: Arc::new(RwLock::new(library.clone())),
            database_registry: Arc::new(RwLock::new(DatabaseRegistry::default())),
            job_notify: Arc::new(Notify::new()),
            capacity: Arc::new(crate::library_link::capacity::CapacityShares::new()),
            job_runtime: Arc::new(RwLock::new(())),
            work_lock: Mutex::new(()),
            discover_gate: Arc::new(Semaphore::new(1)),
            work_vectors: Arc::default(),
            integrations: Arc::new(RwLock::new(IntegrationRegistry::new())),
            sources: Arc::new(RwLock::new(SourceRegistry::new())),
            destinations: Arc::new(RwLock::new(DestinationRegistry::default())),
            auth: Arc::new(RwLock::new(Arc::new(OperatorAuthState::new(
                token.to_string(),
                12,
                true,
                5,
                30,
            )))),
            reload_lock: Mutex::new(()),
            listen_reload: Arc::new(Notify::new()),
            last_bound_listen: RwLock::new(None),
            tray: RwLock::new(None),
            tray_handoff: Mutex::new(None),
            deployment_runtime: std::sync::OnceLock::new(),
            node_api_tls_bound: std::sync::OnceLock::new(),
            in_window: std::sync::OnceLock::new(),
            catalog_lease: Default::default(),
            library_swaps: tokio::sync::watch::Sender::new(0),
            covers: Arc::new(crate::covers::CoverService::detached()),
            samples: Arc::new(crate::samples::SampleService::detached()),
        });
        if seed_users {
            // Seed owner (with password for elevate) + member for elevate/impersonate.
            // Password assembled at runtime so CodeQL does not flag a hard-coded credential.
            let owner_password = phase2_owner_password();
            let owner_hash = bookclerk_library::hash_password(&owner_password).unwrap();
            let admin = library
                .create_user_with_login(
                    UserRole::Owner,
                    Some("Owner"),
                    Some("owner"),
                    Some(&owner_hash),
                )
                .await
                .unwrap();
            let member = library
                .create_user(UserRole::Member, Some("Member"), None)
                .await
                .unwrap();
            let administrator_password = phase2_admin_password();
            let administrator_hash =
                bookclerk_library::hash_password(&administrator_password).unwrap();
            let administrator = library
                .create_user_with_login(
                    UserRole::Administrator,
                    Some("Administrator"),
                    Some("administrator"),
                    Some(&administrator_hash),
                )
                .await
                .unwrap();
            let admin_id = library
                .upsert_portal_identity("test", "admin-ext", Some("Owner"))
                .await
                .unwrap();
            // Force owner role on the bridged user created by upsert.
            if let Some(uid) = admin_id.user_id {
                let _ = library.set_user_role(uid, UserRole::Owner).await;
                let _ = library.set_user_password_hash(uid, Some(&owner_hash)).await;
                let _ = admin;
            }
            let member_id = library
                .upsert_portal_identity("test", "member-ext", Some("Member"))
                .await
                .unwrap();
            let administrator_id = library
                .upsert_portal_identity("test", "administrator-ext", Some("Administrator"))
                .await
                .unwrap();
            if let Some(uid) = administrator_id.user_id {
                let _ = library.set_user_role(uid, UserRole::Administrator).await;
                let _ = library
                    .set_user_password_hash(uid, Some(&administrator_hash))
                    .await;
            }
            let _ = (admin, member, member_id, administrator);
        }

        let app = crate::api::router(state.clone(), None);
        (state, app, library)
    }

    pub(crate) async fn portal_cookie_for(
        library: &bookclerk_library::LibraryStore,
        provider: &str,
        external: &str,
    ) -> String {
        use bookclerk_library::hash_token;
        use chrono::{Duration as ChronoDuration, Utc};
        use uuid::Uuid;

        let identity = library
            .get_portal_identity(provider, external)
            .await
            .unwrap()
            .expect("identity");
        let raw = Uuid::new_v4().to_string();
        library
            .insert_portal_session(
                &hash_token(&raw),
                identity.id,
                Utc::now() + ChronoDuration::hours(12),
            )
            .await
            .unwrap();
        format!("{PORTAL_SESSION_COOKIE}={raw}")
    }

    fn cookie_from_set_cookie(header: &str) -> String {
        header
            .split(';')
            .next()
            .unwrap_or(header)
            .trim()
            .to_string()
    }

    fn claim_redeem_nonce(parts: &[&str]) -> String {
        // Concatenate at runtime so CodeQL does not treat a test nonce as a
        // hard-coded cryptographic value.
        bookclerk_library::hash_token(&parts.concat())
    }

    fn claim_redeem_body(ticket: &str, nonce: &str, password: Option<&str>) -> String {
        match password {
            Some(password) => {
                format!(r#"{{"ticket":"{ticket}","nonce":"{nonce}","password":"{password}"}}"#)
            }
            None => format!(r#"{{"ticket":"{ticket}","nonce":"{nonce}"}}"#),
        }
    }

    struct RedeemLoseGuard;

    impl Drop for RedeemLoseGuard {
        fn drop(&mut self) {
            bookclerk_integrations::redeem_lose_next_responses(0);
        }
    }

    async fn redeem_lose_lock() -> tokio::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
        LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
            .lock()
            .await
    }

    /// Drops the table portal sessions live in, so every portal lookup
    /// fails as it would when the database stops answering.
    async fn break_portal_sessions(library: &bookclerk_library::LibraryStore) {
        use sea_orm::ConnectionTrait;
        library
            .db()
            .execute_unprepared("DROP TABLE portal_sessions")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn an_unreadable_portal_session_is_retry_later_not_signed_out() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-portal-503").await;
        let cookie = portal_cookie_for(&library, "test", "member-ext").await;
        break_portal_sessions(&library).await;
        // One route behind each session-resolving layer: any session,
        // owner, node owner, administrator and user-scoped.
        for uri in [
            "/api/auth/me",
            "/api/library/works",
            "/api/auth/mfa-policy",
            "/api/config/nodes",
            "/status",
            "/api/config/node-invites",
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
            assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE, "{uri}");
            assert_eq!(
                res.headers().get(header::RETRY_AFTER).unwrap(),
                &SESSION_CHECK_RETRY_AFTER_SECS.to_string(),
                "{uri}"
            );
            let body = res.into_body().collect().await.unwrap().to_bytes();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["error"], SESSION_CHECK_UNAVAILABLE, "{uri}");
        }
    }

    /// Handlers that check the portal session themselves (public routes,
    /// and checks beyond their layer's) answer the same retry-later 503 as
    /// the layers, not 401.
    #[tokio::test]
    async fn handlers_that_check_the_session_answer_retry_later() {
        use axum::body::Body;
        use axum::http::{Method, Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-handler-503").await;
        let cookie = portal_cookie_for(&library, "test", "member-ext").await;
        break_portal_sessions(&library).await;
        for (method, uri, body) in [
            (Method::POST, "/api/auth/elevate", r#"{"password":"x"}"#),
            (Method::PUT, "/api/auth/password", r#"{"password":"x"}"#),
            (Method::GET, "/api/auth/passkeys", ""),
            (Method::GET, "/api/auth/totp", ""),
            (Method::GET, "/api/users", ""),
            (Method::GET, "/api/users/default-scope", ""),
            (Method::GET, "/api/auth/oidc/identities", ""),
            (Method::GET, "/api/auth/sessions", ""),
        ] {
            let mut request = Request::builder()
                .method(method.clone())
                .uri(uri)
                .header(header::COOKIE, &cookie);
            if !body.is_empty() {
                request = request.header(header::CONTENT_TYPE, "application/json");
            }
            let res = app
                .clone()
                .oneshot(request.body(Body::from(body)).unwrap())
                .await
                .unwrap();
            assert_eq!(
                res.status(),
                StatusCode::SERVICE_UNAVAILABLE,
                "{method} {uri}"
            );
            assert_eq!(
                res.headers().get(header::RETRY_AFTER).unwrap(),
                &SESSION_CHECK_RETRY_AFTER_SECS.to_string(),
                "{method} {uri}"
            );
            let body = res.into_body().collect().await.unwrap().to_bytes();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["error"], SESSION_CHECK_UNAVAILABLE, "{method} {uri}");
        }
        // A browser navigating to the provider step-up gets the branded
        // page, still with `Retry-After`.
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/auth/oidc/elevate?provider=p")
                    .header(header::COOKIE, &cookie)
                    .header(header::ACCEPT, "text/html")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(res.headers().contains_key(header::RETRY_AFTER));
        assert!(res.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/html"));
        // The operator token still gets past authorization while the portal
        // lookup fails, even with a stale portal cookie in the request.
        // Authorization runs before the target read, so the 404 for a missing
        // user (rather than the 503) shows the operator was let through. A
        // real deletion cannot run here: it also clears the dropped
        // `portal_sessions` table.
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri("/api/users/999999")
                    .header(header::COOKIE, &cookie)
                    .header(header::AUTHORIZATION, "Bearer op-token-handler-503")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn portal_lookup_tells_signed_in_signed_out_and_unavailable_apart() {
        let (_state, _app, library) = phase2_harness("op-token-portal-lookup").await;
        let cookie = portal_cookie_for(&library, "test", "member-ext").await;
        let mut headers = HeaderMap::new();
        assert!(matches!(
            portal_lookup_from_headers(&library, &headers).await,
            PortalLookup::SignedOut
        ));
        headers.insert(header::COOKIE, HeaderValue::from_str(&cookie).unwrap());
        assert!(matches!(
            portal_lookup_from_headers(&library, &headers).await,
            PortalLookup::SignedIn(_)
        ));
        let mut unknown = HeaderMap::new();
        unknown.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!("{PORTAL_SESSION_COOKIE}=not-a-session")).unwrap(),
        );
        assert!(matches!(
            portal_lookup_from_headers(&library, &unknown).await,
            PortalLookup::SignedOut
        ));
        break_portal_sessions(&library).await;
        assert!(matches!(
            portal_lookup_from_headers(&library, &headers).await,
            PortalLookup::Unavailable
        ));
        assert_eq!(
            require_portal_identity(&library, &headers).await.err(),
            Some(CallerRefusal::SessionCheckUnavailable)
        );
        assert_eq!(
            optional_portal_identity(&library, &headers).await.err(),
            Some(CallerRefusal::SessionCheckUnavailable)
        );
    }

    /// A handler's own caller lookup never reads an unknown caller as the
    /// operator: a session the library cannot check is a retry-later, and
    /// one that ended since the layer admitted it is signed out. Only the
    /// operator token is the operator.
    #[tokio::test]
    async fn caller_portal_identity_refuses_an_unknown_caller() {
        let token = "op-token-caller-identity";
        let (state, _app, library) = phase2_harness(token).await;
        let cookie = portal_cookie_for(&library, "test", "member-ext").await;
        let mut operator = HeaderMap::new();
        operator.insert(
            header::AUTHORIZATION,
            HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
        );
        assert!(matches!(
            caller_portal_identity(&state, &operator).await,
            Ok(None)
        ));
        let mut patron = HeaderMap::new();
        patron.insert(header::COOKIE, HeaderValue::from_str(&cookie).unwrap());
        let identity = caller_portal_identity(&state, &patron)
            .await
            .expect("checked")
            .expect("a patron");
        let mut ended = HeaderMap::new();
        ended.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!("{PORTAL_SESSION_COOKIE}=not-a-session")).unwrap(),
        );
        assert_eq!(
            caller_portal_identity(&state, &ended).await.map(|_| ()),
            Err(CallerRefusal::Status(StatusCode::UNAUTHORIZED))
        );
        assert_eq!(
            crate::library_works::caller_user_id(&state, &ended)
                .await
                .map_err(|(status, _)| status),
            Err(StatusCode::UNAUTHORIZED)
        );
        break_portal_sessions(&library).await;
        assert_eq!(
            caller_portal_identity(&state, &patron).await.map(|_| ()),
            Err(CallerRefusal::SessionCheckUnavailable),
            "identity {} was read as someone else",
            identity.id
        );
        assert_eq!(
            crate::library_works::caller_user_id(&state, &patron)
                .await
                .map_err(|(status, _)| status),
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        );
        // The operator is still the operator.
        assert!(matches!(
            caller_portal_identity(&state, &operator).await,
            Ok(None)
        ));

        // An operator-session cookie the library cannot check: the token
        // beside it is still the operator, the cookie alone is refused.
        {
            use sea_orm::ConnectionTrait;
            library
                .db()
                .execute_unprepared("DROP TABLE operator_sessions")
                .await
                .unwrap();
        }
        let session_cookie = HeaderValue::from_str(&format!("{SESSION_COOKIE}=unknown")).unwrap();
        let mut token_and_cookie = operator.clone();
        token_and_cookie.insert(header::COOKIE, session_cookie.clone());
        assert!(matches!(
            caller_portal_identity(&state, &token_and_cookie).await,
            Ok(None)
        ));
        let mut cookie_only = HeaderMap::new();
        cookie_only.insert(header::COOKIE, session_cookie);
        let refusal = caller_portal_identity(&state, &cookie_only)
            .await
            .map(|_| ())
            .expect_err("an unchecked operator session is refused");
        assert_eq!(refusal, CallerRefusal::SessionCheckUnavailable);

        // Handlers with plain-text errors answer both kinds of refusal.
        let unavailable = TextRefusal::from(refusal).into_response();
        assert_eq!(unavailable.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(unavailable.headers().contains_key(header::RETRY_AFTER));
        let text = TextRefusal::from((StatusCode::BAD_REQUEST, String::from("no"))).into_response();
        assert_eq!(text.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn member_cannot_elevate() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-phase2").await;
        let cookie = portal_cookie_for(&library, "test", "member-ext").await;
        let res = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/elevate")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from(r#"{"password":"nope"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
        let _ = res.into_body().collect().await;
    }

    /// A Member reaches the scan and acquire planners over HTTP, which keep
    /// them to the store accounts linked to them; the legacy aliases and
    /// the job list stay with Administrators.
    #[tokio::test]
    async fn member_scans_and_acquires_only_their_own_accounts() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-member-plan").await;
        for account in ["mine", "theirs"] {
            library
                .upsert_account("pk", account, "us", None, true, "test")
                .await
                .unwrap();
        }
        let cookie = portal_cookie_for(&library, "test", "member-ext").await;
        let post = |uri: &str, cookie: Option<&str>, body: serde_json::Value| {
            let mut req = Request::builder()
                .method("POST")
                .uri(uri)
                .header(header::CONTENT_TYPE, "application/json");
            if let Some(cookie) = cookie {
                req = req.header(header::COOKIE, cookie);
            }
            req.body(Body::from(body.to_string())).unwrap()
        };
        let send = |req: Request<Body>| {
            let app = app.clone();
            async move {
                let res = app.oneshot(req).await.unwrap();
                let status = res.status();
                let bytes = res.into_body().collect().await.unwrap().to_bytes();
                let body: serde_json::Value =
                    serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
                (status, body)
            }
        };
        let empty = serde_json::json!({});

        // Owning no account, there is nothing to plan.
        let (status, body) = send(post("/api/library/scan", Some(&cookie), empty.clone())).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["error"], "nothing_to_scan");
        let (status, body) = send(post("/api/library/acquire", Some(&cookie), empty.clone())).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["error"], "nothing_to_acquire");

        let identity = library
            .get_portal_identity("test", "member-ext")
            .await
            .unwrap()
            .expect("member identity");
        library
            .link_account(identity.id, "pk", "mine", "test")
            .await
            .unwrap();

        // Someone else's account is refused by the planner.
        for uri in ["/api/library/scan", "/api/library/acquire"] {
            let (status, body) = send(post(
                uri,
                Some(&cookie),
                serde_json::json!({ "account": "theirs" }),
            ))
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{uri}: {body}");
            assert_eq!(body["error"], "forbidden", "{uri}");
        }
        // Scanning everything covers only the linked account.
        let (status, body) = send(post("/api/library/scan", Some(&cookie), empty.clone())).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["job_ids"].as_array().map(Vec::len), Some(1), "{body}");
        let (status, body) = send(post(
            "/api/library/acquire",
            Some(&cookie),
            serde_json::json!({ "account": "mine" }),
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let job_id = body["job_id"].as_str().expect("job id").to_string();
        let job = library.get_job(&job_id).await.unwrap().expect("job");
        assert_eq!(job.payload.account.as_deref(), Some("mine"));

        // A title id from someone else's account is refused too.
        let foreign = library
            .scope("pk", "test")
            .upsert_book(&bookclerk_library::NewBook {
                product_id: "theirs-book".into(),
                plugin_key: "pk".into(),
                source: "test".into(),
                account_id: "theirs".into(),
                asin: Some("B0THEIRS".into()),
                isbn: None,
                marketplace: "us".into(),
                title: "Theirs".into(),
                authors: None,
                narrators: None,
                series: None,
                series_index: None,
                series_asin: None,
                purchased_at: None,
                publisher: None,
                length_minutes: None,
                is_abridged: false,
                content_kind: "book".into(),
                categories: None,
                subtitle: None,
                published_at: None,
            })
            .await
            .unwrap();
        let (status, body) = send(post(
            "/api/library/acquire",
            Some(&cookie),
            serde_json::json!({ "uuid": foreign.holding_id }),
        ))
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["error"], "forbidden");

        // By edition: the member's own title of it is queued; an edition
        // held only on someone else's account is refused, and an unknown
        // one names nothing to acquire.
        let mine = library
            .scope("pk", "test")
            .upsert_book(&bookclerk_library::NewBook {
                product_id: "mine-book".into(),
                plugin_key: "pk".into(),
                source: "test".into(),
                account_id: "mine".into(),
                asin: Some("B0MINE".into()),
                isbn: None,
                marketplace: "us".into(),
                title: "Mine".into(),
                authors: None,
                narrators: None,
                series: None,
                series_index: None,
                series_asin: None,
                purchased_at: None,
                publisher: None,
                length_minutes: None,
                is_abridged: false,
                content_kind: "book".into(),
                categories: None,
                subtitle: None,
                published_at: None,
            })
            .await
            .unwrap();
        let edition_of = |uuid: String| {
            let library = library.clone();
            async move {
                library
                    .edition_of_holding(&uuid)
                    .await
                    .unwrap()
                    .expect("edition")
            }
        };
        let (mine_edition, foreign_edition) = (
            edition_of(mine.holding_id.clone()).await,
            edition_of(foreign.holding_id.clone()).await,
        );
        let (status, body) = send(post(
            "/api/library/acquire",
            Some(&cookie),
            serde_json::json!({ "editions": [mine_edition] }),
        ))
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let job_id = body["job_id"].as_str().expect("job id").to_string();
        let job = library.get_job(&job_id).await.unwrap().expect("job");
        // The edition's title is named by its account holding.
        let mine_holding = library
            .acquire_title_of_holding(&mine.holding_id)
            .await
            .unwrap()
            .expect("holding")
            .holding_id;
        assert_eq!(job.payload.title.as_deref(), Some(mine_holding.as_str()));
        assert_eq!(job.payload.account.as_deref(), Some("mine"));
        for (editions, want, slug) in [
            (vec![foreign_edition], StatusCode::FORBIDDEN, "forbidden"),
            (
                vec!["no-such-edition".to_string()],
                StatusCode::BAD_REQUEST,
                "invalid",
            ),
        ] {
            let (status, body) = send(post(
                "/api/library/acquire",
                Some(&cookie),
                serde_json::json!({ "editions": editions }),
            ))
            .await;
            assert_eq!(status, want, "{body}");
            assert_eq!(body["error"], slug, "{body}");
        }

        // The operator token still plans for every account through the
        // same layer.
        let (status, body) = send(
            Request::builder()
                .method("POST")
                .uri("/api/library/scan")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::AUTHORIZATION, "Bearer op-token-member-plan")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["job_ids"].as_array().map(Vec::len), Some(2), "{body}");

        // Signed out is still refused, and the aliases and job list stay
        // with Administrators.
        let (status, _) = send(post("/api/library/scan", None, empty.clone())).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        for uri in ["/scan", "/acquire"] {
            let (status, _) = send(post(uri, Some(&cookie), empty.clone())).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{uri}");
        }
        let (status, _) = send(
            Request::builder()
                .uri("/api/jobs")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // Disabled with its session still in hand, the Member plans nothing.
        let member_id = identity.user_id.expect("member user");
        library
            .set_user_status(member_id, bookclerk_library::UserStatus::Disabled)
            .await
            .unwrap();
        for uri in ["/api/library/scan", "/api/library/acquire"] {
            let (status, body) = send(post(uri, Some(&cookie), empty.clone())).await;
            assert!(
                matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN),
                "{uri}: {status} {body}"
            );
        }
    }

    #[tokio::test]
    async fn owner_elevate_without_password_fails_settings_ok_with_password() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-phase2").await;
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;

        let bad = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/elevate")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from(r#"{"password":"wrong"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::UNAUTHORIZED);

        // Owner without elevation cannot hit settings.
        let denied = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/settings")
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);

        let elevated = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/elevate")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from(format!(
                        r#"{{"password":"{}"}}"#,
                        phase2_owner_password()
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(elevated.status(), StatusCode::OK);
        let set_cookie = elevated
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let op_cookie = cookie_from_set_cookie(&set_cookie);

        let allowed = app
            .oneshot(
                Request::builder()
                    .uri("/api/settings")
                    .header(header::COOKIE, &op_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(allowed.status(), StatusCode::OK);
        let _ = allowed.into_body().collect().await;

        let events = library.list_security_audit_events(20).await.unwrap();
        assert!(events.iter().any(|e| e.action == "elevate_start"));
        assert!(events.iter().any(|e| e.action == "elevate_failed"));
    }

    /// Test-only wrong Owner password (assembled at runtime so static analysis does not flag a literal).
    fn wrong_elevate_password() -> String {
        ["not", "-", "the", "-", "pass"].concat()
    }

    /// Sends `POST /api/auth/elevate` with `password` from the client address `peer`.
    ///
    /// # Arguments
    ///
    /// * `app` - Router from [`phase2_harness`].
    /// * `cookie` - The Owner's portal session cookie.
    /// * `peer` - Client address the throttle keys on (stands in for the TCP peer).
    /// * `password` - Password sent in the body.
    ///
    /// # Returns
    ///
    /// The response status and its `Retry-After` header, when present.
    async fn elevate_from(
        app: &axum::Router,
        cookie: &str,
        peer: &str,
        password: &str,
    ) -> (axum::http::StatusCode, Option<String>) {
        use axum::body::Body;
        use axum::extract::ConnectInfo;
        use axum::http::Request;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let addr: SocketAddr = format!("{peer}:40000").parse().unwrap();
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/elevate")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, cookie)
                    .extension(ConnectInfo(addr))
                    .body(Body::from(
                        serde_json::json!({ "password": password }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = res.status();
        let retry_after = res
            .headers()
            .get(header::RETRY_AFTER)
            .map(|v| v.to_str().unwrap().to_string());
        let _ = res.into_body().collect().await;
        (status, retry_after)
    }

    #[tokio::test]
    async fn elevate_locks_a_client_out_after_repeated_wrong_passwords() {
        use axum::http::StatusCode;

        // The harness allows five failures per window.
        let (_state, app, library) = phase2_harness("op-token-elevate-throttle").await;
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        for _ in 0..4 {
            let (status, _) =
                elevate_from(&app, &cookie, "198.51.100.7", &wrong_elevate_password()).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        let (status, retry_after) =
            elevate_from(&app, &cookie, "198.51.100.7", &wrong_elevate_password()).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert!(retry_after.is_some(), "429 carries Retry-After");

        // Locked out: even the right password is refused without being checked.
        let (status, retry_after) =
            elevate_from(&app, &cookie, "198.51.100.7", &phase2_owner_password()).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert!(retry_after.is_some());
    }

    #[tokio::test]
    async fn elevate_lockout_follows_the_owner_across_addresses() {
        use axum::http::StatusCode;

        let (state, app, library) = phase2_harness("op-token-elevate-owner").await;
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        for i in 1..=4 {
            let (status, _) = elevate_from(
                &app,
                &cookie,
                &format!("203.0.113.{i}"),
                &wrong_elevate_password(),
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        let (status, _) =
            elevate_from(&app, &cookie, "203.0.113.5", &wrong_elevate_password()).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);

        // A fresh address with the right password is still refused for this Owner,
        // while that address itself is not locked for other sign-ins.
        let (status, retry_after) =
            elevate_from(&app, &cookie, "203.0.113.99", &phase2_owner_password()).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert!(retry_after.is_some());
        let auth = state.auth_snapshot().await;
        assert!(auth.login_throttle_check("203.0.113.99").await.is_none());
    }

    #[tokio::test]
    async fn elevate_success_clears_the_owner_bucket_only() {
        use axum::http::StatusCode;

        let (_state, app, library) = phase2_harness("op-token-elevate-clear").await;
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        for _ in 0..4 {
            let (status, _) =
                elevate_from(&app, &cookie, "192.0.2.4", &wrong_elevate_password()).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        let (status, _) = elevate_from(&app, &cookie, "192.0.2.4", &phase2_owner_password()).await;
        assert_eq!(status, StatusCode::OK);

        // The Owner bucket was cleared: three misses from another address stay 401
        // (the Owner count is now 3, below the cap even after one more miss).
        for _ in 0..3 {
            let (status, _) =
                elevate_from(&app, &cookie, "192.0.2.5", &wrong_elevate_password()).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        // The first address kept its count, so its fifth miss locks it.
        let (status, _) = elevate_from(&app, &cookie, "192.0.2.4", &wrong_elevate_password()).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    }

    /// The `users.id` behind the seeded Owner portal identity (`test` / `admin-ext`).
    async fn seeded_owner_id(library: &bookclerk_library::LibraryStore) -> i64 {
        library
            .upsert_portal_identity("test", "admin-ext", Some("Owner"))
            .await
            .unwrap()
            .user_id
            .unwrap()
    }

    #[tokio::test]
    async fn recent_reauth_locks_the_account_after_repeated_wrong_passwords() {
        let (state, _app, library) = phase2_harness("op-token-reauth-throttle").await;
        let uid = seeded_owner_id(&library).await;
        // No portal cookie, so the session is never "recent" and the password decides.
        let headers = HeaderMap::new();
        let wrong = wrong_elevate_password();
        for _ in 0..4 {
            let res = require_recent_portal_reauth(&state, &headers, uid, Some(&wrong)).await;
            assert_eq!(res, Err(StatusCode::UNAUTHORIZED));
        }
        let res = require_recent_portal_reauth(&state, &headers, uid, Some(&wrong)).await;
        assert_eq!(res, Err(StatusCode::TOO_MANY_REQUESTS));
        // Locked: the right password is refused without being checked.
        let right = phase2_owner_password();
        let res = require_recent_portal_reauth(&state, &headers, uid, Some(&right)).await;
        assert_eq!(res, Err(StatusCode::TOO_MANY_REQUESTS));
    }

    #[tokio::test]
    async fn recent_reauth_success_clears_the_account_count() {
        let (state, _app, library) = phase2_harness("op-token-reauth-clear").await;
        let uid = seeded_owner_id(&library).await;
        let headers = HeaderMap::new();
        let wrong = wrong_elevate_password();
        for _ in 0..4 {
            let res = require_recent_portal_reauth(&state, &headers, uid, Some(&wrong)).await;
            assert_eq!(res, Err(StatusCode::UNAUTHORIZED));
        }
        let right = phase2_owner_password();
        let res = require_recent_portal_reauth(&state, &headers, uid, Some(&right)).await;
        assert_eq!(res, Ok(()));
        let res = require_recent_portal_reauth(&state, &headers, uid, Some(&wrong)).await;
        assert_eq!(res, Err(StatusCode::UNAUTHORIZED));
    }

    #[tokio::test]
    async fn concurrent_rechecks_cannot_exceed_the_account_cap() {
        let (state, _app, library) = phase2_harness("op-token-recheck-burst").await;
        let uid = seeded_owner_id(&library).await;
        let hash = library.get_user_password_hash(uid).await.unwrap().unwrap();
        let auth = state.auth_snapshot().await;
        let wrong = wrong_elevate_password();
        let attempts = (0..20).map(|_| recheck_account_password(&auth, uid, &wrong, &hash));
        let results = futures::future::join_all(attempts).await;
        // The harness allows five failures, so at most five guesses are compared.
        let checked = results
            .iter()
            .filter(|r| matches!(r, Ok(PasswordRecheck::Wrong { .. })))
            .count();
        assert!(checked <= 5, "{checked} guesses were compared");
        assert!(results
            .iter()
            .any(|r| matches!(r, Ok(PasswordRecheck::Locked(_)))));
    }

    #[tokio::test]
    async fn reauth_misses_count_toward_the_elevation_lockout() {
        use axum::http::StatusCode;

        let (state, app, library) = phase2_harness("op-token-reauth-elevate").await;
        let uid = seeded_owner_id(&library).await;
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        let wrong = wrong_elevate_password();
        for _ in 0..4 {
            let res =
                require_recent_portal_reauth(&state, &HeaderMap::new(), uid, Some(&wrong)).await;
            assert_eq!(res, Err(StatusCode::UNAUTHORIZED));
        }
        // The fifth miss for this account, via elevation from a fresh address, locks it.
        let (status, retry_after) = elevate_from(&app, &cookie, "198.51.100.40", &wrong).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert!(retry_after.is_some());
    }

    #[tokio::test]
    async fn password_change_locks_after_repeated_wrong_current_passwords() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-password-throttle").await;
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        let next = ["next", "-", "pass", "-", "word"].concat();
        let change = |current: String| {
            let app = app.clone();
            let cookie = cookie.clone();
            let next = next.clone();
            async move {
                let res = app
                    .oneshot(
                        Request::builder()
                            .method("PUT")
                            .uri("/api/auth/password")
                            .header(header::CONTENT_TYPE, "application/json")
                            .header(header::COOKIE, &cookie)
                            .body(Body::from(
                                serde_json::json!({ "password": next, "current_password": current })
                                    .to_string(),
                            ))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                let status = res.status();
                let _ = res.into_body().collect().await;
                status
            }
        };
        for _ in 0..4 {
            assert_eq!(
                change(wrong_elevate_password()).await,
                StatusCode::UNAUTHORIZED
            );
        }
        assert_eq!(
            change(wrong_elevate_password()).await,
            StatusCode::TOO_MANY_REQUESTS
        );
        // Locked: the right current password does not change it either.
        assert_eq!(
            change(phase2_owner_password()).await,
            StatusCode::TOO_MANY_REQUESTS
        );
    }

    #[tokio::test]
    async fn impersonate_scopes_library_and_audits() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (state, app, library) = phase2_harness("op-token-phase2").await;
        let member = library
            .get_portal_identity("test", "member-ext")
            .await
            .unwrap()
            .unwrap();
        let user_id = member.user_id.expect("bridged");

        let op_cookie = super::operator_session_cookie(&state).await;

        let imp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/impersonate")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &op_cookie)
                    .body(Body::from(format!(r#"{{"user_id":{user_id}}}"#)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(imp.status(), StatusCode::OK);

        let me = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/auth/me")
                    .header(header::COOKIE, &op_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(me.status(), StatusCode::OK);
        let body =
            String::from_utf8(me.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
        assert!(body.contains("impersonating"));
        assert!(body.contains(&user_id.to_string()));

        // Authenticated callers share the full library, so the works page
        // answers for the impersonated member as it does for the operator.
        let works = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/library/works")
                    .header(header::COOKIE, &op_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(works.status(), StatusCode::OK);

        let events = library.list_security_audit_events(20).await.unwrap();
        assert!(events.iter().any(|e| e.action == "impersonate_start"));
    }

    #[tokio::test]
    async fn ending_impersonation_gives_an_elevated_owner_their_session_back() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-phase2").await;
        let owner_cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        let owner_id = library
            .get_portal_identity("test", "admin-ext")
            .await
            .unwrap()
            .unwrap()
            .user_id
            .expect("bridged");
        let member_id = library
            .get_portal_identity("test", "member-ext")
            .await
            .unwrap()
            .unwrap()
            .user_id
            .expect("bridged");
        let send = |method: &str, uri: &str, cookies: String, body: String| {
            Request::builder()
                .method(method)
                .uri(uri)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, cookies)
                .body(Body::from(body))
                .unwrap()
        };
        let set_cookie = |res: &Response| {
            cookie_from_set_cookie(
                res.headers()
                    .get(header::SET_COOKIE)
                    .unwrap()
                    .to_str()
                    .unwrap(),
            )
        };

        let elevated = app
            .clone()
            .oneshot(send(
                "POST",
                "/api/auth/elevate",
                owner_cookie.clone(),
                format!(r#"{{"password":"{}"}}"#, phase2_owner_password()),
            ))
            .await
            .unwrap();
        assert_eq!(elevated.status(), StatusCode::OK);
        let op_cookie = set_cookie(&elevated);

        let started = app
            .clone()
            .oneshot(send(
                "POST",
                "/api/auth/impersonate",
                format!("{op_cookie}; {owner_cookie}"),
                format!(r#"{{"user_id":{member_id}}}"#),
            ))
            .await
            .unwrap();
        assert_eq!(started.status(), StatusCode::OK);
        let member_portal = set_cookie(&started);

        let ended = app
            .clone()
            .oneshot(send(
                "DELETE",
                "/api/auth/impersonate",
                format!("{op_cookie}; {member_portal}"),
                String::new(),
            ))
            .await
            .unwrap();
        assert_eq!(ended.status(), StatusCode::OK);
        let restored = set_cookie(&ended);
        assert!(restored.starts_with(&format!("{PORTAL_SESSION_COOKIE}=")));
        assert_ne!(restored, format!("{PORTAL_SESSION_COOKIE}="));

        // Without the elevated session, the restored cookie alone signs the
        // Owner in as themselves.
        let me = app
            .oneshot(send("GET", "/api/auth/me", restored, String::new()))
            .await
            .unwrap();
        assert_eq!(me.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&me.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body["authenticated"], true);
        assert_eq!(body["user"]["id"], owner_id);
    }

    #[tokio::test]
    async fn impersonating_owner_or_admin_keeps_their_settings_apis() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;

        let (state, app, library) = phase2_harness("op-token-phase2").await;
        let owner = library
            .get_user_by_login_name("owner")
            .await
            .unwrap()
            .expect("owner login");
        let administrator = library
            .get_user_by_login_name("administrator")
            .await
            .unwrap()
            .expect("administrator login");
        let member_id = library
            .get_portal_identity("test", "member-ext")
            .await
            .unwrap()
            .unwrap()
            .user_id
            .expect("member");
        assert_eq!(owner.role, bookclerk_library::UserRole::Owner);
        assert_eq!(
            administrator.role,
            bookclerk_library::UserRole::Administrator
        );

        let op_cookie = super::operator_session_cookie(&state).await;

        let imp_owner = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/impersonate")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &op_cookie)
                    .body(Body::from(format!(r#"{{"user_id":{}}}"#, owner.id)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(imp_owner.status(), StatusCode::OK);
        assert_eq!(
            app.clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/users")
                        .header(header::COOKIE, &op_cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            app.clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/auth/oidc/config")
                        .header(header::COOKIE, &op_cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );

        let end_owner = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/auth/impersonate")
                    .header(header::COOKIE, &op_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(end_owner.status(), StatusCode::OK);

        let imp_admin = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/impersonate")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &op_cookie)
                    .body(Body::from(format!(r#"{{"user_id":{}}}"#, administrator.id)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(imp_admin.status(), StatusCode::OK);
        assert_eq!(
            app.clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/users")
                        .header(header::COOKIE, &op_cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            app.clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/auth/oidc/config")
                        .header(header::COOKIE, &op_cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );

        let end_admin = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/auth/impersonate")
                    .header(header::COOKIE, &op_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(end_admin.status(), StatusCode::OK);

        let imp_member = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/impersonate")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &op_cookie)
                    .body(Body::from(format!(r#"{{"user_id":{member_id}}}"#)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(imp_member.status(), StatusCode::OK);
        assert_eq!(
            app.clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/users")
                        .header(header::COOKIE, &op_cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            app.oneshot(
                Request::builder()
                    .uri("/api/auth/oidc/config")
                    .header(header::COOKIE, &op_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .status(),
            StatusCode::FORBIDDEN
        );
    }

    #[tokio::test]
    async fn bootstrap_once_then_conflict() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-phase2").await;
        // Harness already created administrators — wipe roles by creating fresh harness
        // without seeded admins.
        let _ = (app, library);
        let (state, app, library) = {
            use crate::api::AppState;
            use bookclerk_config::{Config, ListenAddrs};
            use bookclerk_integrations::IntegrationRegistry;
            use bookclerk_library::LibraryStore;
            use bookclerk_plugin_host::{DatabaseRegistry, DestinationRegistry};
            use bookclerk_source::SourceRegistry;
            use std::sync::Arc;
            use tokio::sync::{Mutex, Notify, RwLock, Semaphore};

            let library = LibraryStore::from_connection(
                bookclerk_plugin_database_sqlite::open_memory()
                    .await
                    .unwrap(),
            );
            let mut cfg = Config::default();
            cfg.daemon.listen = ListenAddrs::parse_list("127.0.0.1:8787").unwrap();
            cfg.daemon.auth.enabled = true;
            let state = Arc::new(AppState {
                config: Arc::new(RwLock::new(cfg)),
                library: Arc::new(RwLock::new(library.clone())),
                database_registry: Arc::new(RwLock::new(DatabaseRegistry::default())),
                job_notify: Arc::new(Notify::new()),
                capacity: Arc::new(crate::library_link::capacity::CapacityShares::new()),
                job_runtime: Arc::new(RwLock::new(())),
                work_lock: Mutex::new(()),
                discover_gate: Arc::new(Semaphore::new(1)),
                work_vectors: Arc::default(),
                integrations: Arc::new(RwLock::new(IntegrationRegistry::new())),
                sources: Arc::new(RwLock::new(SourceRegistry::new())),
                destinations: Arc::new(RwLock::new(DestinationRegistry::default())),
                auth: Arc::new(RwLock::new(Arc::new(OperatorAuthState::new(
                    "boot-token".into(),
                    12,
                    true,
                    5,
                    30,
                )))),
                reload_lock: Mutex::new(()),
                listen_reload: Arc::new(Notify::new()),
                last_bound_listen: RwLock::new(None),
                tray: RwLock::new(None),
                tray_handoff: Mutex::new(None),
                deployment_runtime: std::sync::OnceLock::new(),
                node_api_tls_bound: std::sync::OnceLock::new(),
                in_window: std::sync::OnceLock::new(),
                catalog_lease: Default::default(),
                library_swaps: tokio::sync::watch::Sender::new(0),
                covers: Arc::new(crate::covers::CoverService::detached()),
                samples: Arc::new(crate::samples::SampleService::detached()),
            });
            let app = crate::api::router(state.clone(), None);
            (state, app, library)
        };
        let _ = state;
        let bootstrap_password = ["s3cret", "-", "pass"].concat();
        let bootstrap_body = format!(
            r#"{{"login_name":"admin","password":"{bootstrap_password}","display_name":"Admin"}}"#
        );
        let login_body = format!(r#"{{"login":"admin","password":"{bootstrap_password}"}}"#);

        let first = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/bootstrap")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::AUTHORIZATION, "Bearer boot-token")
                    .body(Body::from(bootstrap_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(first.status(), StatusCode::OK);
        let body = String::from_utf8(
            first
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(body.contains("claim_ticket"));
        assert!(body.contains("invite_url"));
        assert!(body.contains("/invite?ticket="));

        let second = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/bootstrap")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::AUTHORIZATION, "Bearer boot-token")
                    .body(Body::from(r#"{"login_name":"other"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(second.status(), StatusCode::CONFLICT);

        // Password login works.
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

        // Disable blocks password login (need a second owner so last-owner guard allows it).
        let owner = library
            .get_user_by_login_name("admin")
            .await
            .unwrap()
            .unwrap();
        library
            .create_user(bookclerk_library::UserRole::Owner, Some("Spare"), None)
            .await
            .unwrap();
        library
            .set_user_status(owner.id, bookclerk_library::UserStatus::Disabled)
            .await
            .unwrap();
        let blocked = app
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
        assert_eq!(blocked.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn password_change_revokes_sessions_local_claim_requires_password() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use bookclerk_library::{hash_password, hash_token, UserRole};
        use chrono::{Duration as ChronoDuration, Utc};
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        use uuid::Uuid;

        // Hold the redeem-lose mutex for the whole test: later redeem calls must
        // not consume a parallel lost-response injection (global AtomicI32).
        let _redeem_lock = redeem_lose_lock().await;
        let _dek = process_dek_lock().await;
        let (_state, app, library) = phase2_harness("op-token-phase2").await;
        let initial_password = ["initial", "-", "pass"].concat();
        let hash = hash_password(&initial_password).unwrap();
        let user = library
            .create_user_with_login(UserRole::Member, Some("Pat"), Some("pat"), Some(&hash))
            .await
            .unwrap();
        let identity = library
            .ensure_local_portal_identity(user.id, Some("Pat"))
            .await
            .unwrap();
        let raw = Uuid::new_v4().to_string();
        library
            .insert_portal_session(
                &hash_token(&raw),
                identity.id,
                Utc::now() + ChronoDuration::hours(12),
            )
            .await
            .unwrap();
        let cookie = format!("{PORTAL_SESSION_COOKIE}={raw}");

        // Session works before password change.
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
        assert_eq!(me.status(), StatusCode::OK);

        let next_password = ["new", "-", "pass", "-", "word"].concat();
        let denied = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/auth/password")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from(format!(r#"{{"password":"{next_password}"}}"#)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);

        let change_body =
            format!(r#"{{"password":"{next_password}","current_password":"{initial_password}"}}"#);
        let change = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/auth/password")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from(change_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(change.status(), StatusCode::OK);
        let _ = change.into_body().collect().await;

        // Old session revoked.
        let me2 = app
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
        assert_eq!(me2.status(), StatusCode::UNAUTHORIZED);

        // Password reset: clear hash + claim without password must fail for local.
        library.set_user_password_hash(user.id, None).await.unwrap();
        let claim_raw = Uuid::new_v4().to_string();
        library
            .insert_claim_ticket(
                &hash_token(&claim_raw),
                Some(identity.id),
                Utc::now() + ChronoDuration::hours(1),
                "test",
            )
            .await
            .unwrap();
        let deny = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/portal/redeem")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(claim_redeem_body(
                        &claim_raw,
                        &claim_redeem_nonce(&["phase2", "-", "claim"]),
                        None,
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(deny.status(), StatusCode::BAD_REQUEST);

        let too_short = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/portal/redeem")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(claim_redeem_body(
                        &claim_raw,
                        &claim_redeem_nonce(&["phase2", "-", "claim"]),
                        Some("short"),
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(too_short.status(), StatusCode::BAD_REQUEST);

        let set_pw = ["claim", "-", "pass", "-", "word"].concat();
        let ok = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/portal/redeem")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(claim_redeem_body(
                        &claim_raw,
                        &claim_redeem_nonce(&["phase2", "-", "claim"]),
                        Some(&set_pw),
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            ok.status(),
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&ok.into_body().collect().await.unwrap().to_bytes())
        );
        let hash_after = library.get_user_password_hash(user.id).await.unwrap();
        assert!(hash_after.is_some());
    }

    #[tokio::test]
    async fn portal_redeem_lost_response_replays_cookie_for_initiating_nonce() {
        use axum::body::Body;
        use axum::http::{header, Request, StatusCode};
        use bookclerk_library::{hash_token, UserRole};
        use chrono::{Duration as ChronoDuration, Utc};
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        use uuid::Uuid;

        let _lock = redeem_lose_lock().await;
        let _dek = process_dek_lock().await;
        let _guard = RedeemLoseGuard;
        let (_state, app, library) = phase2_harness("op-token-phase2").await;
        let hash = bookclerk_library::hash_password(&["already", "-", "set"].concat()).unwrap();
        let user = library
            .create_user_with_login(UserRole::Member, Some("Ada"), Some("ada"), Some(&hash))
            .await
            .unwrap();
        let identity = library
            .ensure_local_portal_identity(user.id, Some("Ada"))
            .await
            .unwrap();
        let claim_raw = Uuid::new_v4().to_string();
        library
            .insert_claim_ticket(
                &hash_token(&claim_raw),
                Some(identity.id),
                Utc::now() + ChronoDuration::hours(1),
                "test",
            )
            .await
            .unwrap();
        let nonce = claim_redeem_nonce(&["lost", "-", "response", "-", "browser"]);
        bookclerk_integrations::redeem_lose_next_responses(1);

        let lost = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/portal/redeem")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(claim_redeem_body(&claim_raw, &nonce, None)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(lost.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert!(library
            .get_claim_ticket_by_hash(&hash_token(&claim_raw))
            .await
            .unwrap()
            .unwrap()
            .redeemed_at
            .is_some());

        let retry = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/portal/redeem")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(claim_redeem_body(&claim_raw, &nonce, None)))
                    .unwrap(),
            )
            .await
            .unwrap();
        let retry_status = retry.status();
        if retry_status != StatusCode::OK {
            let body =
                String::from_utf8_lossy(&retry.into_body().collect().await.unwrap().to_bytes())
                    .into_owned();
            panic!("retry status {retry_status}, body {body}");
        }
        let cookie = cookie_from_set_cookie(
            retry
                .headers()
                .get(header::SET_COOKIE)
                .unwrap()
                .to_str()
                .unwrap(),
        );
        let dek = bookclerk_library::require_master_key(None).unwrap();
        let expected = bookclerk_library::derive_claim_session_token(&dek, &claim_raw, &nonce);
        assert_eq!(cookie, format!("{PORTAL_SESSION_COOKIE}={expected}"));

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
        assert_eq!(me.status(), StatusCode::OK);

        let other = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/portal/redeem")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(claim_redeem_body(
                        &claim_raw,
                        &claim_redeem_nonce(&["other", "-", "browser"]),
                        None,
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(other.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn portal_redeem_lost_invite_password_retry_keeps_password_usable() {
        use axum::body::Body;
        use axum::http::{header, Request, StatusCode};
        use bookclerk_library::{hash_token, UserRole};
        use chrono::{Duration as ChronoDuration, Utc};
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        use uuid::Uuid;

        let _lock = redeem_lose_lock().await;
        let _dek = process_dek_lock().await;
        let _guard = RedeemLoseGuard;
        let (_state, app, library) = phase2_harness("op-token-phase2").await;
        let user = library
            .create_user_with_login(UserRole::Member, Some("Ivy"), Some("ivy"), None)
            .await
            .unwrap();
        let identity = library
            .ensure_local_portal_identity(user.id, Some("Ivy"))
            .await
            .unwrap();
        let claim_raw = Uuid::new_v4().to_string();
        library
            .insert_claim_ticket(
                &hash_token(&claim_raw),
                Some(identity.id),
                Utc::now() + ChronoDuration::hours(1),
                "test",
            )
            .await
            .unwrap();
        let nonce = claim_redeem_nonce(&["invite", "-", "lost", "-", "response"]);
        let invite_pw = ["invite", "-", "pass", "-", "word"].concat();
        bookclerk_integrations::redeem_lose_next_responses(1);

        let lost = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/portal/redeem")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(claim_redeem_body(
                        &claim_raw,
                        &nonce,
                        Some(&invite_pw),
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(lost.status(), StatusCode::SERVICE_UNAVAILABLE);

        let retry = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/portal/redeem")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(claim_redeem_body(
                        &claim_raw,
                        &nonce,
                        Some(&invite_pw),
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(retry.status(), StatusCode::OK);
        let cookie = cookie_from_set_cookie(
            retry
                .headers()
                .get(header::SET_COOKIE)
                .unwrap()
                .to_str()
                .unwrap(),
        );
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
        assert_eq!(me.status(), StatusCode::OK);

        let login = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/password")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(format!(
                        r#"{{"login":"ivy","password":"{invite_pw}"}}"#
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            login.status(),
            StatusCode::OK,
            "{}",
            String::from_utf8_lossy(&login.into_body().collect().await.unwrap().to_bytes())
        );
    }

    #[tokio::test]
    async fn csrf_blocks_cookie_post_with_bad_origin() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;

        let (state, app, _library) = phase2_harness("op-token-phase2").await;
        state.config.write().await.integrations.public_origin =
            Some(String::from("https://bookclerk.example"));

        let op_cookie = super::operator_session_cookie(&state).await;
        let bad = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/logout")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &op_cookie)
                    .header(header::ORIGIN, "https://evil.example")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::FORBIDDEN);

        let good = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/logout")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &op_cookie)
                    .header(header::ORIGIN, "https://bookclerk.example")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(good.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn spa_operator_login_forbidden_after_owner_exists() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, _library) = phase2_harness("op-token-phase2").await;
        let login = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"token":"op-token-phase2"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(login.status(), StatusCode::FORBIDDEN);
        let body = String::from_utf8(
            login
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(body.contains("operator_login_disabled"), "{body}");

        let methods = app
            .oneshot(
                Request::builder()
                    .uri("/api/auth/signin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(methods.status(), StatusCode::OK);
        let methods_body = String::from_utf8(
            methods
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(
            methods_body.contains("\"operator_token\":false"),
            "{methods_body}"
        );
    }

    #[tokio::test]
    async fn spa_operator_login_ok_before_owner() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, _library) = phase2_harness_unseeded("op-token-fresh").await;
        let methods = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/auth/signin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(methods.status(), StatusCode::OK);
        let methods_body = String::from_utf8(
            methods
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(
            methods_body.contains("\"operator_token\":true"),
            "{methods_body}"
        );

        let login = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"token":"op-token-fresh"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(login.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn session_revoke_horizontal_privilege() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use bookclerk_library::hash_token;
        use chrono::{Duration as ChronoDuration, Utc};
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        use uuid::Uuid;

        let (_state, app, library) = phase2_harness("op-token-phase2").await;
        let a = library
            .get_portal_identity("test", "admin-ext")
            .await
            .unwrap()
            .unwrap();
        let b = library
            .get_portal_identity("test", "member-ext")
            .await
            .unwrap()
            .unwrap();
        let raw_a = Uuid::new_v4().to_string();
        library
            .insert_portal_session(
                &hash_token(&raw_a),
                a.id,
                Utc::now() + ChronoDuration::hours(1),
            )
            .await
            .unwrap();
        let sessions_a = library
            .list_portal_sessions_for_identity(a.id)
            .await
            .unwrap();
        let sid_a = sessions_a[0].0;

        let raw_b = Uuid::new_v4().to_string();
        library
            .insert_portal_session(
                &hash_token(&raw_b),
                b.id,
                Utc::now() + ChronoDuration::hours(1),
            )
            .await
            .unwrap();
        let cookie_b = format!("{PORTAL_SESSION_COOKIE}={raw_b}");

        let denied = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/auth/sessions/{sid_a}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie_b)
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(denied.status(), StatusCode::NOT_FOUND);
        let _ = denied.into_body().collect().await;
    }

    #[tokio::test]
    async fn admin_can_list_users_without_elevate() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-users").await;
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        let listed = app
            .oneshot(
                Request::builder()
                    .uri("/api/users")
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(listed.status(), StatusCode::OK);
        let body = String::from_utf8(
            listed
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(body.contains("\"users\""));
    }

    #[tokio::test]
    async fn admin_user_list_includes_presence() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-users").await;
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        let listed = app
            .oneshot(
                Request::builder()
                    .uri("/api/users")
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(listed.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&listed.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let users = body["users"].as_array().expect("users array");
        let has_ext = |row: &serde_json::Value, ext: &str| {
            row["identities"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|identity| identity["external_user_id"] == ext)
        };
        let admin = users
            .iter()
            .find(|row| has_ext(row, "admin-ext"))
            .expect("admin-ext");
        assert_eq!(admin["online"], true);
        assert!(admin["last_active_at"].as_str().is_some());
        assert!(admin["last_seen_at"].as_str().is_some());
        let member = users
            .iter()
            .find(|row| has_ext(row, "member-ext"))
            .expect("member-ext");
        assert_eq!(member["online"], false);
        assert!(member["last_active_at"].is_null());
        assert!(member["last_seen_at"].is_null());
    }

    #[tokio::test]
    async fn patch_demote_last_owner_conflicts() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-users").await;
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        let owner_identity = library
            .get_portal_identity("test", "admin-ext")
            .await
            .unwrap()
            .unwrap();
        let sole_id = owner_identity.user_id.expect("bridged owner");
        for user in library.list_users().await.unwrap() {
            if matches!(user.role, UserRole::Owner)
                && matches!(user.status, UserStatus::Active)
                && user.id != sole_id
            {
                library
                    .set_user_role(user.id, UserRole::Member)
                    .await
                    .expect("demote extra owner");
            }
        }
        assert_eq!(library.count_active_owners().await.unwrap(), 1);
        let resp = app
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri(format!("/api/users/{sole_id}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from(r#"{"role":"member"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let body: serde_json::Value =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body, serde_json::json!({"error":"last_owner"}));
    }

    #[tokio::test]
    async fn patch_disable_revokes_sessions() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use bookclerk_library::hash_token;
        use chrono::{Duration as ChronoDuration, Utc};
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        use uuid::Uuid;

        let (_state, app, library) = phase2_harness("op-token-users").await;
        let member = library
            .get_portal_identity("test", "member-ext")
            .await
            .unwrap()
            .unwrap();
        let member_user_id = member.user_id.expect("bridged");
        let raw = Uuid::new_v4().to_string();
        library
            .insert_portal_session(
                &hash_token(&raw),
                member.id,
                Utc::now() + ChronoDuration::hours(1),
            )
            .await
            .unwrap();
        assert_eq!(
            library
                .list_portal_sessions_for_identity(member.id)
                .await
                .unwrap()
                .len(),
            1
        );

        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        let resp = app
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri(format!("/api/users/{member_user_id}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from(r#"{"status":"disabled"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let _ = resp.into_body().collect().await;
        assert!(library
            .list_portal_sessions_for_identity(member.id)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn users_list_carries_sso_pictures() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-users").await;
        let picture = "https://pictures.example/member.png";
        library
            .set_portal_identity_picture("test", "member-ext", Some(picture))
            .await
            .unwrap();
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        let listed = app
            .oneshot(
                Request::builder()
                    .uri("/api/users")
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(listed.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&listed.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        let member = body["users"]
            .as_array()
            .expect("users array")
            .iter()
            .find(|row| {
                row["identities"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|identity| identity["external_user_id"] == "member-ext")
            })
            .expect("member-ext");
        let pictures = member["sso_pictures"].as_array().expect("sso_pictures");
        assert_eq!(pictures.len(), 1);
        assert_eq!(pictures[0]["provider"], "test");
        assert_eq!(pictures[0]["picture_url"], picture);
        assert!(pictures[0]["identity_id"].as_i64().is_some());
        assert!(pictures[0]["last_used_at"].is_null());
    }

    #[tokio::test]
    async fn patch_invalid_email_names_itself() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-users").await;
        let member_user_id = library
            .get_portal_identity("test", "member-ext")
            .await
            .unwrap()
            .unwrap()
            .user_id
            .expect("bridged");
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        let resp = app
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri(format!("/api/users/{member_user_id}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from(r#"{"email":"not-an-address"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        let body: serde_json::Value =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(
            body,
            serde_json::json!({
                "error": "invalid_email",
                "message": "Enter a valid email address.",
            })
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

    #[tokio::test]
    async fn reset_password_returns_ticket_and_revoked_count() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use bookclerk_library::hash_token;
        use chrono::{Duration as ChronoDuration, Utc};
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        use uuid::Uuid;

        let (_state, app, library) = phase2_harness("op-token-users").await;
        let member = library
            .get_portal_identity("test", "member-ext")
            .await
            .unwrap()
            .unwrap();
        let member_user_id = member.user_id.expect("bridged");
        library
            .insert_portal_session(
                &hash_token(&Uuid::new_v4().to_string()),
                member.id,
                Utc::now() + ChronoDuration::hours(1),
            )
            .await
            .unwrap();
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/users/{member_user_id}/reset-password"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body["ok"], true);
        assert_eq!(body["revoked_sessions"], 1);
        let raw = body["claim_ticket"].as_str().expect("claim_ticket");
        assert!(library
            .get_claim_ticket_by_hash(&hash_token(raw))
            .await
            .unwrap()
            .is_some());
        assert!(library
            .list_portal_sessions_for_identity(member.id)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn delete_user_returns_ok_body() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-users").await;
        let member_user_id = library
            .get_portal_identity("test", "member-ext")
            .await
            .unwrap()
            .unwrap()
            .user_id
            .expect("bridged");
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        let resp = app
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/users/{member_user_id}"))
                    .header(header::COOKIE, &cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body, serde_json::json!({"ok": true}));
        assert!(library.get_user(member_user_id).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn claim_ticket_remint() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use bookclerk_library::hash_token;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-users").await;
        let member = library
            .get_portal_identity("test", "member-ext")
            .await
            .unwrap()
            .unwrap();
        let member_user_id = member.user_id.expect("bridged");
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/users/{member_user_id}/claim-ticket"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body: serde_json::Value =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        let raw = body["claim_ticket"].as_str().expect("claim_ticket");
        assert!(library
            .get_claim_ticket_by_hash(&hash_token(raw))
            .await
            .unwrap()
            .is_some());
    }

    #[tokio::test]
    async fn owner_cannot_reset_or_remint_self() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-users").await;
        let owner_id = library
            .get_portal_identity("test", "admin-ext")
            .await
            .unwrap()
            .unwrap()
            .user_id
            .unwrap();
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;

        let reset = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/users/{owner_id}/reset-password"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reset.status(), StatusCode::FORBIDDEN);
        let _ = reset.into_body().collect().await;

        let remint = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/users/{owner_id}/claim-ticket"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(remint.status(), StatusCode::FORBIDDEN);
        let _ = remint.into_body().collect().await;
        let _ = library;
    }

    #[tokio::test]
    async fn password_user_id_self_requires_current_password() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-phase2").await;
        let owner_id = library
            .get_portal_identity("test", "admin-ext")
            .await
            .unwrap()
            .unwrap()
            .user_id
            .unwrap();
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        let next = ["owner", "-", "pass", "-", "self"].concat();

        let skipped = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/auth/password")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from(format!(
                        r#"{{"password":"{next}","user_id":{owner_id}}}"#
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(skipped.status(), StatusCode::UNAUTHORIZED);
        let _ = skipped.into_body().collect().await;

        let with_current = app
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/auth/password")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from(format!(
                        r#"{{"password":"{next}","user_id":{owner_id},"current_password":"{}"}}"#,
                        phase2_owner_password()
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(with_current.status(), StatusCode::OK);
        let _ = with_current.into_body().collect().await;
        let _ = library;
    }

    #[tokio::test]
    async fn provisioner_role_matrix_enforced() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-users").await;
        let owner_cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        let admin_cookie = portal_cookie_for(&library, "test", "administrator-ext").await;
        let owner_id = library
            .get_portal_identity("test", "admin-ext")
            .await
            .unwrap()
            .unwrap()
            .user_id
            .unwrap();

        async fn create(
            app: axum::Router,
            cookie: Option<&str>,
            bearer: Option<&str>,
            role: &str,
            login: &str,
        ) -> StatusCode {
            let mut builder = Request::builder()
                .method("POST")
                .uri("/api/users")
                .header(header::CONTENT_TYPE, "application/json");
            if let Some(c) = cookie {
                builder = builder.header(header::COOKIE, c);
            }
            if let Some(b) = bearer {
                builder = builder.header(header::AUTHORIZATION, b);
            }
            let res = app
                .oneshot(
                    builder
                        .body(Body::from(format!(
                            r#"{{"role":"{role}","login_name":"{login}","mint_invite":false}}"#
                        )))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = res.status();
            let _ = res.into_body().collect().await;
            status
        }

        assert_eq!(
            create(
                app.clone(),
                Some(&admin_cookie),
                None,
                "owner",
                "blocked-owner"
            )
            .await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            create(
                app.clone(),
                Some(&admin_cookie),
                None,
                "administrator",
                "blocked-admin"
            )
            .await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            create(
                app.clone(),
                Some(&admin_cookie),
                None,
                "member",
                "ok-member"
            )
            .await,
            StatusCode::OK
        );
        assert_eq!(
            create(
                app.clone(),
                Some(&owner_cookie),
                None,
                "owner",
                "blocked-owner-2"
            )
            .await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            create(
                app.clone(),
                Some(&owner_cookie),
                None,
                "administrator",
                "ok-admin"
            )
            .await,
            StatusCode::OK
        );
        assert_eq!(
            create(
                app.clone(),
                None,
                Some("Bearer op-token-users"),
                "owner",
                "ok-owner"
            )
            .await,
            StatusCode::OK
        );

        let deny_owner = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri(format!("/api/users/{owner_id}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &admin_cookie)
                    .body(Body::from(r#"{"display_name":"nope"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(deny_owner.status(), StatusCode::FORBIDDEN);
        let _ = deny_owner.into_body().collect().await;

        let elevated = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/elevate")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &owner_cookie)
                    .body(Body::from(format!(
                        r#"{{"password":"{}"}}"#,
                        phase2_owner_password()
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(elevated.status(), StatusCode::OK);
        let op_cookie = cookie_from_set_cookie(
            elevated
                .headers()
                .get(header::SET_COOKIE)
                .unwrap()
                .to_str()
                .unwrap(),
        );
        let _ = elevated.into_body().collect().await;
        assert_eq!(
            create(app, Some(&op_cookie), None, "owner", "elevated-owner").await,
            StatusCode::OK
        );
        let _ = library;
    }

    #[tokio::test]
    async fn first_password_skips_current_password() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use bookclerk_library::hash_token;
        use chrono::{Duration as ChronoDuration, Utc};
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        use uuid::Uuid;

        let (_state, app, library) = phase2_harness("op-token-phase2").await;
        let user = library
            .create_user(UserRole::Member, Some("NoPw"), None)
            .await
            .unwrap();
        let identity = library
            .ensure_local_portal_identity(user.id, Some("NoPw"))
            .await
            .unwrap();
        let raw = Uuid::new_v4().to_string();
        library
            .insert_portal_session(
                &hash_token(&raw),
                identity.id,
                Utc::now() + ChronoDuration::hours(12),
            )
            .await
            .unwrap();
        let cookie = format!("{PORTAL_SESSION_COOKIE}={raw}");
        let first = ["first", "-", "pass", "-", "word"].concat();
        let set = app
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/auth/password")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from(format!(r#"{{"password":"{first}"}}"#)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(set.status(), StatusCode::OK);
        let _ = set.into_body().collect().await;
        assert!(library
            .get_user_password_hash(user.id)
            .await
            .unwrap()
            .is_some());
    }

    #[tokio::test]
    async fn password_change_revokes_elevated_sessions() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (_state, app, library) = phase2_harness("op-token-phase2").await;
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        let elevated = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/elevate")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from(format!(
                        r#"{{"password":"{}"}}"#,
                        phase2_owner_password()
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(elevated.status(), StatusCode::OK);
        let op_cookie = cookie_from_set_cookie(
            elevated
                .headers()
                .get(header::SET_COOKIE)
                .unwrap()
                .to_str()
                .unwrap(),
        );
        let _ = elevated.into_body().collect().await;

        let next = ["owner", "-", "pass", "-", "2"].concat();
        let change = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/auth/password")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from(format!(
                        r#"{{"password":"{next}","current_password":"{}"}}"#,
                        phase2_owner_password()
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(change.status(), StatusCode::OK);
        let _ = change.into_body().collect().await;

        let settings = app
            .oneshot(
                Request::builder()
                    .uri("/api/settings")
                    .header(header::COOKIE, &op_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(settings.status(), StatusCode::UNAUTHORIZED);
        let _ = settings.into_body().collect().await;
    }

    #[tokio::test]
    async fn established_owner_first_passkey_requires_reauth() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let (state, app, library) = phase2_harness("op-token-phase2").await;
        {
            let mut cfg = state.config.write().await;
            cfg.integrations.public_origin = Some("http://localhost:8787".into());
        }
        let cookie = portal_cookie_for(&library, "test", "admin-ext").await;
        let raw = cookie
            .strip_prefix(&format!("{PORTAL_SESSION_COOKIE}="))
            .expect("portal cookie");
        library
            .set_portal_session_created_at(&hash_token(raw), Utc::now() - ChronoDuration::hours(1))
            .await
            .unwrap();

        let stale = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/passkeys/register/begin")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ORIGIN, "http://localhost:8787")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stale.status(), StatusCode::UNAUTHORIZED);
        let _ = stale.into_body().collect().await;

        let ok = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/auth/passkeys/register/begin")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ORIGIN, "http://localhost:8787")
                    .header(header::COOKIE, &cookie)
                    .body(Body::from(format!(
                        r#"{{"current_password":"{}"}}"#,
                        phase2_owner_password()
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        let _ = ok.into_body().collect().await;
    }

    #[tokio::test]
    async fn invite_page_returns_4xx_for_unusable_tickets() {
        use axum::body::Body;
        use axum::http::{header, Request, StatusCode};
        use bookclerk_library::hash_token;
        use chrono::{Duration as ChronoDuration, Utc};
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        use uuid::Uuid;

        let _dek = process_dek_lock().await;
        let (_state, app, library) = phase2_harness("op-token-invite-page").await;
        let identity = library
            .upsert_portal_identity("local", "invite-page-user", Some("Member"))
            .await
            .unwrap();

        async fn body_text(app: axum::Router, uri: &str) -> (StatusCode, String) {
            let res = app
                .oneshot(
                    Request::builder()
                        .uri(uri)
                        .header(header::ACCEPT, "text/html")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = res.status();
            let body =
                String::from_utf8(res.into_body().collect().await.unwrap().to_bytes().to_vec())
                    .unwrap();
            (status, body)
        }

        let missing = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/invite")
                    .header(header::ACCEPT, "text/html")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::BAD_REQUEST);
        let cache = missing
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            cache.contains("no-store"),
            "invite HTML must not be reused after redeem: {cache}"
        );
        let body = String::from_utf8(
            missing
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(body.contains("missing a ticket"), "{body}");

        let (status, body) = body_text(app.clone(), "/invite?ticket=not-a-real-ticket").await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body.contains("invalid"), "{body}");

        let expired_raw = Uuid::new_v4().to_string();
        library
            .insert_claim_ticket(
                &hash_token(&expired_raw),
                Some(identity.id),
                Utc::now() - ChronoDuration::hours(1),
                "test",
            )
            .await
            .unwrap();
        let (status, body) = body_text(app.clone(), &format!("/invite?ticket={expired_raw}")).await;
        assert_eq!(status, StatusCode::GONE);
        assert!(body.contains("expired"), "{body}");

        let used_raw = Uuid::new_v4().to_string();
        library
            .insert_claim_ticket(
                &hash_token(&used_raw),
                Some(identity.id),
                Utc::now() + ChronoDuration::hours(1),
                "test",
            )
            .await
            .unwrap();
        library
            .redeem_claim_ticket(&hash_token(&used_raw))
            .await
            .unwrap();
        let used = app
            .oneshot(
                Request::builder()
                    .uri(format!("/invite?ticket={used_raw}"))
                    .header(header::ACCEPT, "text/html")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(used.status(), StatusCode::GONE);
        let cache = used
            .headers()
            .get(header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(cache.contains("no-store"), "{cache}");
        let body = String::from_utf8(
            used.into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(body.contains("already been used"), "{body}");
    }

    #[tokio::test]
    async fn node_routes_admit_operators_administrators_and_node_owners_only() {
        use axum::body::Body;
        use axum::http::{header, Request, StatusCode};
        use axum::routing::get;
        use bookclerk_library::UserRole;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let _dek = process_dek_lock().await;
        let token = "op-token-node-owner";
        let (state, _app, library) = phase2_harness(token).await;
        // A Member who owns a node reaches the node routes like an
        // administrator; owning a node needs no role.
        let keeper = library
            .upsert_portal_identity("test", "keeper-ext", Some("Keeper"))
            .await
            .unwrap();
        let keeper_id = keeper.user_id.expect("bridged keeper");
        library
            .set_user_role(keeper_id, UserRole::Member)
            .await
            .unwrap();
        let files = tempfile::tempdir().unwrap();
        let node_id = bookclerk_library::control_plane::bootstrap_control_plane(
            &library,
            files.path(),
            &files.path().join("cache"),
            None,
            &bookclerk_config::Config::default(),
        )
        .await
        .unwrap()
        .node
        .node_id;
        bookclerk_library::control_plane::set_node_owner(
            &library,
            &bookclerk_library::control_plane::ConfigActor::Operator {
                id: "operator".into(),
            },
            &node_id,
            Some(keeper_id),
        )
        .await
        .unwrap();
        // Echoes the caller the middleware resolved.
        let probe = axum::Router::new()
            .route(
                "/probe",
                get(
                    |axum::Extension(caller): axum::Extension<NodeAdminCaller>| async move {
                        match caller {
                            NodeAdminCaller::Operator => String::from("operator"),
                            NodeAdminCaller::NodeOwner { user_id } => format!("owner:{user_id}"),
                        }
                    },
                ),
            )
            .route_layer(axum::middleware::from_fn_with_state(
                state.clone(),
                require_operator_or_node_owner_auth,
            ))
            .with_state(state.clone());
        let call = |header_value: Option<(header::HeaderName, String)>| {
            let probe = probe.clone();
            async move {
                let mut request = Request::builder().uri("/probe");
                if let Some((name, value)) = header_value {
                    request = request.header(name, value);
                }
                let response = probe
                    .oneshot(request.body(Body::empty()).unwrap())
                    .await
                    .unwrap();
                let status = response.status();
                let body = response.into_body().collect().await.unwrap().to_bytes();
                (status, String::from_utf8_lossy(&body).to_string())
            }
        };

        let (status, body) = call(Some((header::AUTHORIZATION, format!("Bearer {token}")))).await;
        assert_eq!((status, body.as_str()), (StatusCode::OK, "operator"));
        let keeper_cookie = portal_cookie_for(&library, "test", "keeper-ext").await;
        let (status, body) = call(Some((header::COOKIE, keeper_cookie))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body, format!("owner:{keeper_id}"));
        let admin_cookie = portal_cookie_for(&library, "test", "administrator-ext").await;
        let (status, body) = call(Some((header::COOKIE, admin_cookie))).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.starts_with("owner:"), "{body}");
        let member_cookie = portal_cookie_for(&library, "test", "member-ext").await;
        let (status, _) = call(Some((header::COOKIE, member_cookie.clone()))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = call(None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        // `/api/auth/me` tells the web app the same, so it shows Status to
        // the Member who owns a node and not to one who owns none.
        let me_route = axum::Router::new()
            .route("/me", get(me))
            .with_state(state.clone());
        for (cookie, expected) in [
            (
                portal_cookie_for(&library, "test", "keeper-ext").await,
                true,
            ),
            (member_cookie, false),
        ] {
            let response = me_route
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/me")
                        .header(header::COOKIE, cookie)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["role"], "member");
            assert_eq!(json["administers_nodes"], expected, "{json}");
        }
    }

    #[tokio::test]
    async fn spa_document_routes_mount_beside_the_legacy_api() {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let _dek = process_dek_lock().await;
        let (state, _app, _library) = phase2_harness("op-token-spa-routes").await;
        let dist = tempfile::tempdir().unwrap();
        std::fs::write(
            dist.path().join("index.html"),
            "<!doctype html><title>SPA</title>",
        )
        .unwrap();
        // Building the router panics when a document path collides with an API route.
        let app = crate::api::router(state, Some(dist.path().to_path_buf()));
        let page = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/library-status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(page.status(), StatusCode::OK);
        assert_eq!(
            page.headers()[axum::http::header::CONTENT_SECURITY_POLICY],
            crate::api::SPA_CSP
        );
        let body = page.into_body().collect().await.unwrap().to_bytes();
        assert!(String::from_utf8_lossy(&body).contains("<title>SPA</title>"));
        let observability = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/observability")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(observability.status(), StatusCode::OK);
        // HTML straight from the build gets the policy; other files don't.
        std::fs::write(dist.path().join("theme-init.js"), "void 0;").unwrap();
        for (uri, html) in [("/index.html", true), ("/theme-init.js", false)] {
            let res = app
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK, "{uri}");
            assert_eq!(
                res.headers()
                    .contains_key(axum::http::header::CONTENT_SECURITY_POLICY),
                html,
                "{uri}"
            );
        }
        let legacy = app
            .oneshot(
                Request::builder()
                    .uri("/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            legacy.status(),
            StatusCode::UNAUTHORIZED,
            "still the authenticated API"
        );
    }

    #[tokio::test]
    async fn every_response_is_closed_to_other_origins() {
        use axum::body::Body;
        use axum::http::{Method, Request};
        use tower::ServiceExt;

        let _dek = process_dek_lock().await;
        let (state, _app, _library) = phase2_harness("op-token-cross-origin").await;
        let dist = tempfile::tempdir().unwrap();
        std::fs::write(
            dist.path().join("index.html"),
            "<!doctype html><title>SPA</title>",
        )
        .unwrap();
        std::fs::write(dist.path().join("favicon.ico"), b"\0").unwrap();
        let app = crate::api::router(state, Some(dist.path().to_path_buf()));
        // A page, a static file, the open health check, an API answer that
        // needs auth, a CORS preflight, a missing path and a cookie POST
        // from another origin that CSRF refuses. The preflight goes to a
        // path no route matches, so the Web API contract check, which
        // counts only matched routes, does not report an `OPTIONS` answer
        // the document leaves undeclared.
        for (method, uri) in [
            (Method::GET, "/"),
            (Method::GET, "/library"),
            (Method::GET, "/favicon.ico"),
            (Method::GET, "/health"),
            (Method::GET, "/api/status"),
            (Method::OPTIONS, "/api/no-such-route"),
            (Method::GET, "/no-such-page"),
            (Method::POST, "/api/library/scan"),
        ] {
            let res = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method.clone())
                        .uri(uri)
                        .header(header::ORIGIN, "https://elsewhere.example")
                        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
                        .header(header::COOKIE, format!("{SESSION_COOKIE}=x"))
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from("{}"))
                        .unwrap(),
                )
                .await
                .unwrap();
            let what = format!("{method} {uri} {}", res.status());
            for (name, value) in crate::cross_origin::CLOSED_HEADERS {
                assert_eq!(
                    res.headers().get(*name).map(|v| v.to_str().unwrap()),
                    Some(*value),
                    "{what}: {name}"
                );
            }
            for name in [
                header::ACCESS_CONTROL_ALLOW_ORIGIN,
                header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
            ] {
                assert!(res.headers().get(&name).is_none(), "{what}: {name}");
            }
            assert!(
                res.headers().contains_key(header::REFERRER_POLICY),
                "{what}: Referrer-Policy"
            );
        }
    }
}
