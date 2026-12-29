//! The auth kernel every route layer and handler shares: who a request's
//! caller is ([`UserCaller`], [`CallerSubject`], [`caller_subject`]), how an
//! operator or portal session and a library card are resolved, the auth
//! middleware each route group runs behind (`require_*`), the refusals
//! they answer with, and the operator token state ([`OperatorAuthState`]).
//! Sign-in, user administration and enrollment handlers live in the daemon.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_control_plane::{AdminControl, ScanRequester};
use bookclerk_integrations::identity_from_session;
use bookclerk_library::{
    hash_token, portal_prefs_key, user_prefs_key, LibraryStore, PortalIdentity, UserRole,
    UserStatus, OPERATOR_PREFS_KEY,
};
use chrono::{Duration as ChronoDuration, Utc};
use serde::Serialize;
use tokio::sync::Mutex;
use tokio::time::timeout;
use uuid::Uuid;

use crate::account_throttle::{
    AccountAttempt, AccountRefusal, AccountThrottle, CountRun, Limits, SignInAccount, SignInStep,
};
use crate::api::AppState;

/// HttpOnly cookie name for the operator session id (hashed before persist).
pub const SESSION_COOKIE: &str = bookclerk_config::OPERATOR_SESSION_COOKIE;

/// HttpOnly cookie name for the portal session id (hashed before persist).
pub const PORTAL_SESSION_COOKIE: &str = bookclerk_config::PORTAL_SESSION_COOKIE;

/// Upper bound on library DB lookups during auth; timeout fails closed.
#[doc(hidden)]
pub const AUTH_DB_TIMEOUT: Duration = Duration::from_secs(3);

/// Whether the peer IP matches a trusted-proxy entry (exact address or CIDR).
#[doc(hidden)]
pub fn peer_is_trusted(peer: IpAddr, trusted_proxies: &[String]) -> bool {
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

#[derive(Debug)]
/// Per-client failure window used to lock out brute-force operator and password logins.
struct LoginThrottleBucket {
    /// Which run of the count this is; a new window starts a new one.
    run: CountRun,
    /// Failed attempts in the current window (saturates; lockout at `login_max_failures`).
    failures: u32,
    /// Monotonic start of the current failure window.
    window_start: Instant,
    /// When set, further logins from this client are refused until this instant.
    locked_until: Option<Instant>,
    /// The failures that locked it. A reload can change the cap while an
    /// older request still holds an attempt.
    lockout_cap: u32,
}

/// An attempt [`OperatorAuthState::begin_login_attempt`] let through. It is
/// already counted as a failure: withdraw it, or leave it counted.
#[derive(Debug)]
#[must_use = "an attempt stays counted as a failure until it is withdrawn"]
pub struct ClientAttempt {
    /// The throttle bucket it was counted in.
    key: String,
    /// The run of that bucket's count it was added to.
    run: CountRun,
    /// The lockout it started, when it reached the cap.
    lockout: Option<Duration>,
}

impl ClientAttempt {
    /// The lockout this attempt starts unless it is withdrawn; `None` below
    /// the cap.
    #[must_use]
    pub const fn lockout(&self) -> Option<Duration> {
        self.lockout
    }
}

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
    /// `branch-step-up:<user_id>` (branch consent step-up).
    ///
    /// Shared with the state a reload replaces, so an attempt that began
    /// before the reload settles in the counts that are in use after it.
    login_attempts: Arc<Mutex<HashMap<String, LoginThrottleBucket>>>,
    /// Counts sign-in misses per account in the library, whichever client
    /// they come from. Shared across reloads like [`Self::login_attempts`].
    account_throttle: Arc<AccountThrottle>,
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
            login_attempts: Arc::default(),
            account_throttle: Arc::default(),
        }
    }

    /// Accept `previous`'s token (and any still-valid grace token) for `OPERATOR_TOKEN_GRACE`.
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

    /// Shares `previous`'s sign-in throttle, so a reload keeps its counts.
    ///
    /// Operator sessions live in SQLite (`operator_sessions`) and do not need
    /// to be carried over.
    pub fn take_session_state_from(&mut self, previous: &Self) {
        self.login_attempts = Arc::clone(&previous.login_attempts);
        self.account_throttle = Arc::clone(&previous.account_throttle);
    }

    /// Constant-time compare against the current token or a still-valid grace token.
    pub fn token_matches(&self, candidate: &str) -> bool {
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
    pub async fn login_throttle_check(&self, client_key: &str) -> Option<Duration> {
        let mut map = self.login_attempts.lock().await;
        prune_login_attempts(&mut map, self.login_window, self.login_lockout);
        locked_for(&mut map, client_key)
    }

    /// Increments the client's failure count and returns lockout remaining when the cap is hit.
    pub async fn record_login_failure(&self, client_key: &str) -> Option<Duration> {
        let mut map = self.login_attempts.lock().await;
        prune_login_attempts(&mut map, self.login_window, self.login_lockout);
        self.count_failure(&mut map, client_key).lockout
    }

    /// Adds a failure to `key`'s bucket; answers it with the lockout when
    /// the cap is hit.
    fn count_failure(
        &self,
        map: &mut HashMap<String, LoginThrottleBucket>,
        key: &str,
    ) -> ClientAttempt {
        let now = Instant::now();
        let bucket = map
            .entry(key.to_string())
            .or_insert_with(|| LoginThrottleBucket {
                run: CountRun::next(),
                failures: 0,
                window_start: now,
                locked_until: None,
                lockout_cap: self.login_max_failures,
            });
        if bucket.window_start.elapsed() >= self.login_window {
            bucket.run = CountRun::next();
            bucket.failures = 0;
            bucket.window_start = now;
            bucket.locked_until = None;
        }
        bucket.failures = bucket.failures.saturating_add(1);
        let lockout = (bucket.failures >= self.login_max_failures).then_some(self.login_lockout);
        if let Some(lockout) = lockout {
            bucket.locked_until = Some(now + lockout);
            bucket.lockout_cap = self.login_max_failures;
        }
        ClientAttempt {
            key: key.to_string(),
            run: bucket.run,
            lockout,
        }
    }

    /// Counts an attempt as a failure before it is verified, so attempts
    /// made at once cannot all pass the cap. Withdraw it
    /// ([`Self::withdraw_login_attempt`]) when it turns out right.
    ///
    /// # Arguments
    ///
    /// * `key` - The throttle bucket.
    ///
    /// # Returns
    ///
    /// The counted attempt.
    ///
    /// # Errors
    ///
    /// Returns the time left while the bucket is locked; the attempt is not
    /// counted then and must not be verified.
    pub async fn begin_login_attempt(&self, key: &str) -> Result<ClientAttempt, Duration> {
        let mut map = self.login_attempts.lock().await;
        prune_login_attempts(&mut map, self.login_window, self.login_lockout);
        if let Some(retry_after) = locked_for(&mut map, key) {
            return Err(retry_after);
        }
        Ok(self.count_failure(&mut map, key))
    }

    /// Takes back one attempt counted by [`Self::begin_login_attempt`]; the
    /// bucket's other failures stay. Does nothing once the count it was in is
    /// over.
    pub async fn withdraw_login_attempt(&self, attempt: &ClientAttempt) {
        let mut map = self.login_attempts.lock().await;
        let Some(bucket) = map
            .get_mut(&attempt.key)
            .filter(|bucket| bucket.run == attempt.run)
        else {
            return;
        };
        bucket.failures = bucket.failures.saturating_sub(1);
        if bucket.failures < bucket.lockout_cap {
            bucket.locked_until = None;
        }
        if bucket.failures == 0 {
            map.remove(&attempt.key);
        }
    }

    /// Counts an attempt to sign in to `account` as a miss before it is
    /// verified. It adds to the account's count for `step`, whichever client
    /// and host it comes from; see [`crate::account_throttle`].
    ///
    /// # Arguments
    ///
    /// * `library` - The library that keeps the count.
    /// * `account` - The account the attempt names.
    /// * `step` - The step of signing in it is for.
    /// * `client` - The client's throttle key.
    ///
    /// # Returns
    ///
    /// The counted attempt, to settle once it is verified.
    ///
    /// # Errors
    ///
    /// Returns the time left while the account is locked, or that the
    /// library could not count the attempt; it must not be verified then.
    pub async fn begin_account_attempt(
        &self,
        library: &LibraryStore,
        account: SignInAccount<'_>,
        step: SignInStep,
        client: &str,
    ) -> Result<AccountAttempt, AccountRefusal> {
        let limits = Limits {
            max_failures: self.login_max_failures,
            first_lockout: self.login_lockout,
        };
        self.account_throttle
            .begin(library, limits, account, step, client, Utc::now())
            .await
    }

    /// Clears the count `attempt` went to, once what it presented was right.
    pub async fn account_attempt_succeeded(
        &self,
        library: &LibraryStore,
        attempt: &AccountAttempt,
    ) {
        self.account_throttle.succeed(library, attempt).await;
    }

    /// Takes back `attempt`, which a fault kept from being verified.
    pub async fn withdraw_account_attempt(&self, library: &LibraryStore, attempt: &AccountAttempt) {
        self.account_throttle.withdraw(library, attempt).await;
    }

    /// Remembers that `client` completed a sign-in to `account`, so that
    /// strangers' misses do not lock it out of that account.
    pub async fn remember_sign_in_client(
        &self,
        library: &LibraryStore,
        account: SignInAccount<'_>,
        client: &str,
    ) {
        self.account_throttle
            .remember_client(library, account, client, Utc::now())
            .await;
    }

    /// Uses up the authenticator code of a confirmation counted under
    /// `client_key`; a new code also clears that count. Both happen even when
    /// the caller gives up on it.
    ///
    /// # Arguments
    ///
    /// * `library` - The library that remembers used codes.
    /// * `client_key` - The throttle bucket of the confirmation.
    /// * `user_id` - The user whose code it is.
    /// * `step` - The code's time step.
    ///
    /// # Returns
    ///
    /// Whether the code was new.
    ///
    /// # Errors
    ///
    /// Returns an error when the library could not tell; the code confirms
    /// nothing then.
    pub async fn use_confirming_code_step(
        &self,
        library: &LibraryStore,
        client_key: &str,
        user_id: i64,
        step: u64,
    ) -> bookclerk_library::Result<bool> {
        let attempts = Arc::clone(&self.login_attempts);
        let library = library.clone();
        let client_key = client_key.to_string();
        bookclerk_config::task::spawn(async move {
            let new = library.use_sign_in_code_step(user_id, step).await?;
            if new {
                attempts.lock().await.remove(&client_key);
            }
            Ok(new)
        })
        .await
        .map_err(|err| bookclerk_library::LibraryError::Unavailable(err.to_string()))?
    }

    /// Lifts the lockout for password re-checks, which this host keeps in
    /// memory, of a user whose password was just set. The write that set it
    /// also ended the account's sign-in and password-reset lockouts.
    pub async fn clear_recheck_lockout(&self, user_id: i64) {
        self.clear_login_failures(&password_throttle_key(user_id))
            .await;
    }

    /// Drops the client's throttle bucket after a successful login.
    pub async fn clear_login_failures(&self, client_key: &str) {
        self.login_attempts.lock().await.remove(client_key);
    }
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
    /// What the mail service reported about the address, by the newest
    /// account mail to it: `bounced` (it takes no mail) or `complaint` (the
    /// mail was marked as spam); omitted from JSON when nothing was.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "bounced")]
    pub email_problem: Option<String>,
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
/// Acknowledgement body (`{"ok": true}`) for actions with nothing else to report.
#[doc(hidden)]
pub struct OkResponse {
    /// Always `true`: a failure answers with an error status instead.
    #[schema(example = true)]
    pub(crate) ok: bool,
}

impl OkResponse {
    /// The acknowledgement.
    pub const OK: Self = Self { ok: true };
}

/// JSON error body so branded empty 401/403 copy is not used for portal auth.
///
/// # Arguments
///
/// * `status` - HTTP status for the response.
/// * `error` - Machine-readable slug (`invalid_credentials`, …).
/// * `message` - Caller-facing explanation.
#[doc(hidden)]
pub fn json_auth_error(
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

/// JSON body of a 429 after too many failed sign-in attempts from one client.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct LoginThrottled {
    /// Always `too_many_requests`.
    #[schema(example = "too_many_requests")]
    pub error: &'static str,
    /// Caller-facing explanation naming the wait.
    #[schema(example = "Too many failed login attempts. Try again in 45 seconds.")]
    pub message: String,
    /// Always 429 (duplicates the response status for clients).
    #[schema(example = 429)]
    pub status: u16,
    /// Seconds until this client may try again; the same value as `Retry-After`.
    #[schema(example = 45)]
    pub retry_after_secs: u64,
}

/// Middleware that admits operator sessions or Bearer tokens; impersonation is forbidden except ending it.
///
/// # Errors
///
/// Returns the refusal status (`401`, or `403` where the caller is known
/// but not allowed) when the request is not admitted, and
/// [`CallerRefusal::SessionCheckUnavailable`] when the library could not
/// say who is calling.
pub async fn require_operator_auth(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Result<Response, CallerRefusal> {
    // Clone the auth Arc then drop the RwLock before `next.run` so a config
    // reload writer is not blocked for the full handler duration.
    let auth = state.auth_snapshot().await;
    if !auth.enabled {
        return Ok(next.run(req).await);
    }
    if let Some(op) = resolve_operator_session(&state, &auth, req.headers()).await? {
        // Impersonation drops operator privileges except ending impersonation.
        if op.impersonating_user_id.is_some() {
            let ending =
                req.method() == Method::DELETE && req.uri().path() == "/api/auth/impersonate";
            if ending {
                return Ok(next.run(req).await);
            }
            return Err(StatusCode::FORBIDDEN.into());
        }
        return Ok(next.run(req).await);
    }
    if authorize_operator_bearer_only(&auth, req.headers()) {
        return Ok(next.run(req).await);
    }
    Ok(crate::http_error::operator_sign_in_required())
}

/// Operator token/session **or** an Owner portal session.
///
/// Used for reading the sign-in settings (`[auth.oidc]`, OIDC clients, the
/// second-factor policy), which Owners may see without elevating; changing
/// them needs the operator. Administrators can't see them.
/// Impersonating an Owner is treated as that Owner; impersonating anyone else
/// is refused.
///
/// # Errors
///
/// Returns the refusal status (`401`, or `403` where the caller is known
/// but not allowed) when the request is not admitted, and
/// [`CallerRefusal::SessionCheckUnavailable`] when the library could not
/// say who is calling.
pub async fn require_operator_or_owner_auth(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Result<Response, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    if !auth.enabled {
        return Ok(next.run(req).await);
    }
    if let Some(op) = resolve_operator_session(&state, &auth, req.headers()).await? {
        if let Some(target_id) = op.impersonating_user_id {
            let library = state.library_snapshot().await;
            let (role, _, _, _) = impersonation_caller_identity(&library, target_id).await?;
            if role == "owner" {
                if let Some(denied) =
                    reject_if_enrollment_required(&state, &library, target_id, req.uri().path())
                        .await
                {
                    return Ok(denied);
                }
                return Ok(next.run(req).await);
            }
            return Err(StatusCode::FORBIDDEN.into());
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
        let (role, _, _, _) = resolve_portal_caller_identity(&library, &identity).await?;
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
        return Err(StatusCode::FORBIDDEN.into());
    }
    Err(StatusCode::UNAUTHORIZED.into())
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
#[doc(hidden)]
pub async fn user_administers_nodes(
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
            bookclerk_control_plane::nodes_owned_by(library, user_id),
        )
        .await,
        Ok(Ok(nodes)) if !nodes.is_empty()
    )
}

/// Operator token/session **or** a portal user who may administer the nodes
/// they own. Puts a [`NodeAdminCaller`] in the request extensions; handlers
/// scope what they read and write by it. Impersonating a user acts as that
/// user. A Member who owns no node is refused.
///
/// # Errors
///
/// Returns the refusal status (`401`, or `403` where the caller is known
/// but not allowed) when the request is not admitted, and
/// [`CallerRefusal::SessionCheckUnavailable`] when the library could not
/// say who is calling.
pub async fn require_operator_or_node_owner_auth(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Result<Response, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    if !auth.enabled {
        req.extensions_mut().insert(NodeAdminCaller::Operator);
        return Ok(next.run(req).await);
    }
    if let Some(op) = resolve_operator_session(&state, &auth, req.headers()).await? {
        if let Some(target_id) = op.impersonating_user_id {
            let library = state.library_snapshot().await;
            let (role, _, _, _) = impersonation_caller_identity(&library, target_id).await?;
            if !user_administers_nodes(&library, &role, target_id).await {
                return Err(StatusCode::FORBIDDEN.into());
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
        let (role, _, _, _) = resolve_portal_caller_identity(&library, &identity).await?;
        let Some(user_id) = identity.user_id else {
            return Err(StatusCode::FORBIDDEN.into());
        };
        if !user_administers_nodes(&library, &role, user_id).await {
            return Err(StatusCode::FORBIDDEN.into());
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
    Err(StatusCode::UNAUTHORIZED.into())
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
///
/// # Errors
///
/// Returns the refusal status (`401`, or `403` where the caller is known
/// but not allowed) when the request is not admitted, and
/// [`CallerRefusal::SessionCheckUnavailable`] when the library could not
/// say who is calling.
pub async fn require_operator_or_user_auth(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Result<Response, CallerRefusal> {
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
        Err(UserCallerRefusal::Status(status)) => Err(status.into()),
        Err(UserCallerRefusal::Response(denied)) => Ok(denied),
    }
}

/// Why [`resolve_user_caller`] admitted nobody.
pub enum UserCallerRefusal {
    /// Answer with this status (401 signed out, 403 no user account).
    Status(StatusCode),
    /// Answer with this response (a pending second-factor enrollment, or a
    /// session that could not be checked).
    Response(Response),
}

impl From<CallerRefusal> for UserCallerRefusal {
    fn from(refusal: CallerRefusal) -> Self {
        match refusal {
            CallerRefusal::Status(status) => Self::Status(status),
            CallerRefusal::SessionCheckUnavailable => Self::Response(session_check_unavailable()),
        }
    }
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
    if let Some(op) = resolve_operator_session(state, &auth, headers).await? {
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
///
/// # Errors
///
/// Returns the refusal status (`401`, or `403` where the caller is known
/// but not allowed) when the request is not admitted, and
/// [`CallerRefusal::SessionCheckUnavailable`] when the library could not
/// say who is calling.
pub async fn require_operator_or_administrator_auth(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Result<Response, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    if !auth.enabled {
        req.extensions_mut().insert(ScanRequester::Operator);
        return Ok(next.run(req).await);
    }
    if let Some(op) = resolve_operator_session(&state, &auth, req.headers()).await? {
        if let Some(target_id) = op.impersonating_user_id {
            // Act as the impersonated user for acquire/scan capability.
            let library = state.library_snapshot().await;
            let (role, can_acquire, _, _) =
                impersonation_caller_identity(&library, target_id).await?;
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
            return Err(StatusCode::FORBIDDEN.into());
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
        let (role, can_acquire, _, _) = resolve_portal_caller_identity(&library, &identity).await?;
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
    Err(StatusCode::UNAUTHORIZED.into())
}

/// Allow operator sessions **or** portal sessions (Discover / read-only library).
///
/// # Errors
///
/// Returns the refusal status (`401`, or `403` where the caller is known
/// but not allowed) when the request is not admitted, and
/// [`CallerRefusal::SessionCheckUnavailable`] when the library could not
/// say who is calling.
pub async fn require_operator_or_portal_auth(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Result<Response, CallerRefusal> {
    let auth = state.auth_snapshot().await;
    let (allowed, check_portal) = if !auth.enabled {
        (true, false)
    } else {
        match authorize_operator(&state, &auth, req.headers()).await {
            Ok(true) => (true, false),
            Ok(false) => (false, true),
            // Signing out only ends the sessions the request carries and
            // clears their cookies. Refused, the browser would keep an
            // operator cookie that works once the library answers again.
            Err(CallerRefusal::SessionCheckUnavailable)
                if req.method() == Method::POST && req.uri().path() == "/api/auth/logout" =>
            {
                (true, false)
            }
            Err(refusal) => return Err(refusal),
        }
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
    Err(StatusCode::UNAUTHORIZED.into())
}

/// Resolve portal identity when the caller is not a pure operator.
///
/// When an operator session is impersonating a User, returns that user's portal
/// identity so **prefs / Discover personalization** follow the target. Library
/// browsing is intentionally shared (not filtered by this identity).
///
/// `Ok(None)` means the caller is positively the operator (operator token,
/// an operator session that is not impersonating, or auth turned off), so a
/// handler may treat the request as the operator's. An impersonated user
/// without a portal identity gets their local one, as starting to
/// impersonate gives them, so the request is still theirs. A caller that
/// cannot be identified is never read as the operator: that is an error,
/// like [`caller_subject`] keeps it apart.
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
/// access layer admitted it, 403 when the impersonated user no longer
/// exists or is disabled, and [`CallerRefusal::SessionCheckUnavailable`]
/// when the library failed or did not answer in time.
#[doc(hidden)]
pub async fn caller_portal_identity(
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
            return impersonated_identity(&library, user_id).await.map(Some);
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

/// The portal identity an operator impersonating `user_id` acts with: the
/// user's first, or their local one, created when they have none.
///
/// # Errors
///
/// [`CallerRefusal::Status`] 403 when the user no longer exists or is
/// disabled, or their local identity belongs to someone else, and
/// [`CallerRefusal::SessionCheckUnavailable`] when the library failed or
/// did not answer in time.
async fn impersonated_identity(
    library: &bookclerk_library::LibraryStore,
    user_id: i64,
) -> Result<PortalIdentity, CallerRefusal> {
    let unavailable = |err: &dyn std::fmt::Display| {
        tracing::warn!(user_id, error = %err, "impersonated portal identity lookup failed");
        CallerRefusal::SessionCheckUnavailable
    };
    let user = read_session_user(library, user_id)
        .await?
        .filter(|user| !matches!(user.status, UserStatus::Disabled))
        .ok_or(StatusCode::FORBIDDEN)?;
    let first = timeout(
        AUTH_DB_TIMEOUT,
        library.first_portal_identity_for_user(user_id),
    )
    .await
    .map_err(|err| unavailable(&err))?
    .map_err(|err| unavailable(&err))?;
    if let Some(identity) = first {
        return Ok(identity);
    }
    let local = timeout(
        AUTH_DB_TIMEOUT,
        library.ensure_local_portal_identity(user_id, user.display_name.as_deref()),
    )
    .await
    .map_err(|err| unavailable(&err))?
    .map_err(|err| unavailable(&err))?;
    if local.user_id != Some(user_id) {
        return Err(StatusCode::FORBIDDEN.into());
    }
    Ok(local)
}

/// Who an admitted request acts as, for checks that must fail closed.
///
/// Unlike [`caller_portal_identity`], which answers with the caller's portal
/// identity, this names the caller's library user and keeps "signed out"
/// and "the library did not answer" apart as values, so a patron limit
/// (scope or member control) is lifted only for a caller that is
/// positively the operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub enum CallerSubject {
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
#[doc(hidden)]
pub async fn caller_subject(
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
    if let Some(op) = resolve_operator_session(state, &auth, headers).await? {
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

/// Maps a library user row onto the `/me` user object (no password hash).
#[doc(hidden)]
pub fn auth_me_user(user: &bookclerk_library::UserRecord) -> AuthMeUser {
    AuthMeUser {
        id: user.id,
        role: user.role.as_str().to_string(),
        display_name: user.display_name.clone(),
        email: user.email.clone(),
        has_password: user.has_password,
        email_verified: user.email_verified,
        email_problem: None,
        has_avatar: false,
        avatar_source: crate::profile::avatar_source_wire(user.avatar_source.as_deref()),
        gravatar_hash: crate::profile::gravatar_hash_for(user.email.as_deref()),
        sso_pictures: Vec::new(),
    }
}

/// Map a portal session to first-party role / prefs subject / optional user info.
///
/// # Returns
///
/// The role, whether the user may acquire, the user, and the preferences
/// key. A missing or disabled user, and an identity linked to no user, is a
/// `member` with no user.
///
/// # Errors
///
/// [`CallerRefusal::SessionCheckUnavailable`] when the user could not be
/// read, so a storage error is not mistaken for a missing user.
#[doc(hidden)]
pub async fn resolve_portal_caller_identity(
    library: &bookclerk_library::LibraryStore,
    identity: &PortalIdentity,
) -> Result<(String, bool, Option<AuthMeUser>, String), CallerRefusal> {
    let Some(user_id) = identity.user_id else {
        // Legacy unbridged portal identity — treat as member.
        return Ok((
            String::from("member"),
            false,
            None,
            portal_prefs_key(identity.id),
        ));
    };
    let prefs_key = user_prefs_key(user_id);
    match read_session_user(library, user_id).await? {
        Some(user) => {
            if matches!(user.status, UserStatus::Disabled) {
                tracing::warn!(user_id, "disabled user portal session");
                return Ok((String::from("member"), false, None, prefs_key));
            }
            let role = user.role.as_str().to_string();
            let can_acquire = user.role.is_privileged();
            let me_user = auth_me_user(&user);
            Ok((role, can_acquire, Some(me_user), prefs_key))
        }
        None => {
            tracing::warn!(user_id, "linked user missing for portal identity");
            Ok((String::from("member"), false, None, prefs_key))
        }
    }
}

/// Reads the user a session acts as, within [`AUTH_DB_TIMEOUT`].
///
/// # Returns
///
/// The user, disabled ones included, or `None` when there is no such user.
///
/// # Errors
///
/// [`CallerRefusal::SessionCheckUnavailable`] when the library failed or
/// did not answer in time.
async fn read_session_user(
    library: &bookclerk_library::LibraryStore,
    user_id: i64,
) -> Result<Option<bookclerk_library::UserRecord>, CallerRefusal> {
    match timeout(AUTH_DB_TIMEOUT, request_user(library, user_id)).await {
        Ok(Ok(user)) => Ok(user),
        Ok(Err(err)) => {
            tracing::warn!(user_id, error = %err, "session user lookup failed");
            Err(CallerRefusal::SessionCheckUnavailable)
        }
        Err(_) => {
            tracing::warn!(user_id, "session user lookup timed out");
            Err(CallerRefusal::SessionCheckUnavailable)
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
#[doc(hidden)]
pub enum CallerRefusal {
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
    pub fn answer<R: IntoResponse>(self, answer: impl FnOnce(StatusCode) -> R) -> Response {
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
#[doc(hidden)]
pub enum TextRefusal {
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
#[doc(hidden)]
pub async fn require_portal_identity(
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
#[doc(hidden)]
pub async fn optional_portal_identity(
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
#[doc(hidden)]
pub enum PortalLookup {
    /// The cookie names a live session of a user who is not disabled.
    SignedIn(PortalIdentity),
    /// No cookie, an unknown or expired session, or a disabled user.
    SignedOut,
    /// The library failed or did not answer within `AUTH_DB_TIMEOUT`, so
    /// the session could not be checked.
    Unavailable,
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
/// Only `GET` and `HEAD` requests and the [`READING_POSTS`] get a memo: they
/// change no session, user or identity, so nothing the memo holds goes stale
/// while they run. Every other request reads the library on every lookup.
/// The user row a lookup reads is kept the same way ([`request_user`]). The memo lives only as long as
/// the request and only answers for the same cookie or card; a failed or
/// timed-out lookup is never kept. Work a request spawns onto another task
/// does not see it and reads the library.
#[doc(hidden)]
pub async fn with_request_memo(
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let method = request.method();
    let reads = method == axum::http::Method::GET
        || method == axum::http::Method::HEAD
        || (method == axum::http::Method::POST && READING_POSTS.contains(&request.uri().path()));
    if !reads {
        return next.run(request).await;
    }
    PORTAL_MEMO
        .scope(
            std::cell::RefCell::new(None),
            USER_MEMO.scope(std::cell::RefCell::new(None), next.run(request)),
        )
        .await
}

/// Routes that only read, asked with `POST` because their question is too
/// long for a query string. A page sends several of each. A route belongs
/// here only while its handler changes no session, user or identity.
const READING_POSTS: [&str; 6] = [
    "/api/discover/purchase-hints",
    "/api/discover/purchase-hints/batch",
    "/api/discover/taste/matches",
    "/api/discover/taste/radar",
    "/api/discover/title-meta",
    "/api/discover/title-meta/batch",
];

/// The user `user_id`, read once per request: the session lookup, the
/// second-factor rule and the patron's scope each ask for the row.
///
/// Inside a request with a memo ([`with_request_memo`]) the first read
/// answers the later ones; anywhere else every call reads the library. A
/// failed read is never kept.
///
/// # Errors
///
/// Returns the store's error when the read fails.
#[doc(hidden)]
pub async fn request_user(
    library: &bookclerk_library::LibraryStore,
    user_id: i64,
) -> bookclerk_library::Result<Option<bookclerk_library::UserRecord>> {
    let key = (library.browse_epoch(), user_id);
    let kept = USER_MEMO
        .try_with(|memo| {
            memo.borrow()
                .as_ref()
                .filter(|(of, _)| *of == key)
                .map(|(_, user)| user.clone())
        })
        .ok()
        .flatten();
    if let Some(user) = kept {
        return Ok(user);
    }
    let user = library.get_user(user_id).await?;
    let _ = USER_MEMO.try_with(|memo| *memo.borrow_mut() = Some((key, user.clone())));
    Ok(user)
}

/// What this request already found for the credential hashed as `key`.
#[doc(hidden)]
pub fn memoized_portal(key: &str) -> Option<Option<PortalIdentity>> {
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
#[doc(hidden)]
pub fn memoize_portal(key: String, found: Option<PortalIdentity>) {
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
#[doc(hidden)]
pub async fn portal_lookup_from_headers(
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
        match timeout(AUTH_DB_TIMEOUT, request_user(library, user_id)).await {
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
    let identity = library
        .get_clerk_session_identity(
            &hash_token(token),
            ChronoDuration::days(bookclerk_node_proto::CLERK_IDLE_DAYS),
        )
        .await?;
    if identity.is_some() {
        // The session outlives one claim, so each use renews it.
        bookclerk_config::register_temporary_secret(token);
    }
    Ok(identity)
}

/// What a library card turned out to mean on a route that takes nothing
/// else ([`resolve_card`]).
#[derive(Debug)]
#[doc(hidden)]
pub enum CardLookup {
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
#[doc(hidden)]
pub async fn resolve_card(state: &AppState, token: &str, path: &str) -> CardLookup {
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
#[doc(hidden)]
pub async fn resolve_card_in(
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
    bookclerk_config::register_temporary_secret(token);
    if let Some(user_id) = identity.user_id {
        match timeout(AUTH_DB_TIMEOUT, request_user(library, user_id)).await {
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
#[doc(hidden)]
pub const SESSION_CHECK_RETRY_AFTER_SECS: u64 = 2;

/// Machine slug of [`session_check_unavailable`]'s body.
#[doc(hidden)]
pub const SESSION_CHECK_UNAVAILABLE: &str = "session_check_unavailable";

/// The message of the [`SESSION_CHECK_UNAVAILABLE`] refusal.
#[doc(hidden)]
pub const SESSION_CHECK_UNAVAILABLE_MESSAGE: &str =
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
#[doc(hidden)]
pub fn session_check_unavailable() -> Response {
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

/// True when Bearer or a stored operator session authenticates.
///
/// # Errors
///
/// [`CallerRefusal::SessionCheckUnavailable`] when the session cookie could
/// not be checked.
#[doc(hidden)]
pub async fn authorize_operator(
    state: &AppState,
    auth: &OperatorAuthState,
    headers: &HeaderMap,
) -> Result<bool, CallerRefusal> {
    if authorize_operator_bearer_only(auth, headers) {
        return Ok(true);
    }
    Ok(resolve_operator_session(state, auth, headers)
        .await?
        .is_some())
}

/// True when `Authorization: Bearer` matches the operator token in constant time.
#[doc(hidden)]
pub fn authorize_operator_bearer_only(auth: &OperatorAuthState, headers: &HeaderMap) -> bool {
    bearer_token(headers).is_some_and(|token| auth.token_matches(token))
}

#[derive(Debug, Clone)]
/// Operator session row used after a hashed cookie lookup succeeds.
#[doc(hidden)]
pub struct ResolvedOperatorSession {
    /// SHA hash of the session id stored in `operator_sessions` (never the raw cookie).
    pub token_hash: String,
    /// Owner who elevated when this is a short-lived elevated session.
    pub elevated_from_user_id: Option<i64>,
    /// Target `users.id` when the operator is impersonating.
    pub impersonating_user_id: Option<i64>,
    /// When the session ends; its cookie runs out at the same time.
    pub expires_at: chrono::DateTime<chrono::Utc>,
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
            expires_at: session.expires_at,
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

/// Looks up the hashed operator session cookie, telling "no session" from
/// "the library did not answer".
///
/// # Arguments
///
/// * `state` - Daemon state holding the library.
/// * `auth` - The operator token, which still names the operator when the
///   cookie beside it could not be checked.
/// * `headers` - Request headers carrying the session cookie.
///
/// # Returns
///
/// The session, or `None` without a cookie, for a cookie naming no live
/// session, and for one that could not be checked on a request that also
/// carries the operator token (the caller checks the token next).
///
/// # Errors
///
/// [`CallerRefusal::SessionCheckUnavailable`] when the cookie could not be
/// checked and no operator token came with it. A portal session beside it
/// is not tried: the cookie may name an elevated or impersonating session,
/// and the caller must not act as someone else until that is known.
#[doc(hidden)]
pub async fn resolve_operator_session(
    state: &AppState,
    auth: &OperatorAuthState,
    headers: &HeaderMap,
) -> Result<Option<ResolvedOperatorSession>, CallerRefusal> {
    if session_id_from_headers(headers).is_none() {
        return Ok(None);
    }
    let library = state.library_snapshot().await;
    match lookup_operator_session(&library, headers).await {
        OperatorSessionLookup::Found(session) => Ok(Some(session)),
        OperatorSessionLookup::Absent => Ok(None),
        OperatorSessionLookup::Unavailable => {
            if authorize_operator_bearer_only(auth, headers) {
                Ok(None)
            } else {
                Err(CallerRefusal::SessionCheckUnavailable)
            }
        }
    }
}

/// Role / acquire / portal identity for an impersonated first-party user.
///
/// # Returns
///
/// The role, whether the user may acquire, the user and their portal
/// identity. A missing or disabled user is a `member` with neither.
///
/// # Errors
///
/// [`CallerRefusal::SessionCheckUnavailable`] when the user could not be
/// read, so an impersonated Owner is not refused as a Member.
#[doc(hidden)]
pub async fn impersonation_caller_identity(
    library: &bookclerk_library::LibraryStore,
    user_id: i64,
) -> Result<(String, bool, Option<AuthMeUser>, Option<PortalMeInfo>), CallerRefusal> {
    let Some(user) = read_session_user(library, user_id).await? else {
        return Ok((String::from("member"), false, None, None));
    };
    if matches!(user.status, UserStatus::Disabled) {
        return Ok((String::from("member"), false, None, None));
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
    Ok((role, can_acquire, Some(me_user), portal))
}

/// Who may provision users, and which roles they may assign or manage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub enum Provisioner {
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
    pub fn audit_actor(self) -> String {
        match self {
            Self::Operator => String::from("operator"),
            Self::ElevatedOwner { user_id }
            | Self::Owner { user_id }
            | Self::Administrator { user_id } => format!("user:{user_id}"),
        }
    }

    /// First-party user id for portal provisioners; `None` for the operator principal.
    pub fn user_id(self) -> Option<i64> {
        match self {
            Self::Operator => None,
            Self::ElevatedOwner { user_id }
            | Self::Owner { user_id }
            | Self::Administrator { user_id } => Some(user_id),
        }
    }

    /// Whether this principal may assign `role` (operators and elevated owners: any; owners: not Owner; admins: Member only).
    pub fn can_assign_role(self, role: UserRole) -> bool {
        match self {
            Self::Operator | Self::ElevatedOwner { .. } => true,
            Self::Owner { .. } => !matches!(role, UserRole::Owner),
            Self::Administrator { .. } => matches!(role, UserRole::Member),
        }
    }

    /// Profile patch / self-delete may target the caller. Authenticator reset,
    /// claim remint, and `PUT /api/auth/password` with `user_id` must not.
    pub fn can_manage_target(self, target_role: UserRole, is_self: bool) -> bool {
        if is_self {
            return true;
        }
        self.can_assign_role(target_role)
    }

    /// Provisioning another account: never a self-service shortcut.
    pub fn can_provision_target(self, target_role: UserRole, target_user_id: i64) -> bool {
        self.user_id() != Some(target_user_id) && self.can_assign_role(target_role)
    }
}

/// Resolves the caller as a provisioner; unprivileged portal sessions fail closed.
///
/// Impersonation uses the target user's role (Owner / Administrator), not
/// operator privileges.
#[doc(hidden)]
pub async fn authorize_provisioner(
    state: &AppState,
    auth: &OperatorAuthState,
    headers: &HeaderMap,
    library: &bookclerk_library::LibraryStore,
) -> Result<Provisioner, CallerRefusal> {
    if !auth.enabled {
        return Ok(Provisioner::Operator);
    }
    if let Some(op) = resolve_operator_session(state, auth, headers).await? {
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
    let (role, _, user, _) = resolve_portal_caller_identity(library, &identity).await?;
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
#[doc(hidden)]
pub async fn require_admin_control(
    library: &bookclerk_library::LibraryStore,
    actor: Provisioner,
    control: bookclerk_control_plane::AdminControl,
) -> Result<(), StatusCode> {
    let Provisioner::Administrator { user_id } = actor else {
        return Ok(());
    };
    match bookclerk_control_plane::admin_may(library, user_id, control).await {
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
#[doc(hidden)]
pub async fn require_requester_control(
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
    match bookclerk_control_plane::admin_may(&library, user_id, control).await {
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
#[doc(hidden)]
pub async fn library_administrator(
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
) -> Result<Provisioner, CallerRefusal> {
    let user = read_session_user(library, user_id)
        .await?
        .ok_or(StatusCode::FORBIDDEN)?;
    if matches!(user.status, UserStatus::Disabled) {
        return Err(StatusCode::FORBIDDEN.into());
    }
    match user.role {
        UserRole::Owner => Ok(Provisioner::Owner { user_id }),
        UserRole::Administrator => Ok(Provisioner::Administrator { user_id }),
        UserRole::Member => Err(StatusCode::FORBIDDEN.into()),
    }
}

/// Extracts a non-empty Bearer token from `Authorization`; missing or empty fails closed.
#[doc(hidden)]
pub fn bearer_token(headers: &HeaderMap) -> Option<&str> {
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

/// Raw operator session id from the session cookie (hashed before any DB lookup).
#[doc(hidden)]
pub fn session_id_from_headers(headers: &HeaderMap) -> Option<String> {
    cookie_value(headers, SESSION_COOKIE)
}

/// First non-empty Cookie header value for `name`.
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
#[doc(hidden)]
pub fn password_throttle_key(user_id: i64) -> String {
    format!("password:{user_id}")
}

/// Time left of `key`'s lockout (at least a second); an expired one is
/// cleared with its failures.
fn locked_for(map: &mut HashMap<String, LoginThrottleBucket>, key: &str) -> Option<Duration> {
    let bucket = map.get_mut(key)?;
    let until = bucket.locked_until?;
    let now = Instant::now();
    if now < until {
        return Some((until - now).max(Duration::from_secs(1)));
    }
    bucket.run = CountRun::next();
    bucket.failures = 0;
    bucket.locked_until = None;
    bucket.window_start = now;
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

#[doc(hidden)]
pub use bookclerk_library::local_access::constant_time_eq;
tokio::task_local! {
    /// What portal session lookups found during the current HTTP request
    /// ([`with_request_memo`]): the hash of the cookie or library card that
    /// was looked up, and what it named. A Discover page read asked the
    /// same question four times (preferences, scope, prices, the route's
    /// own guard), each a session, identity and user read.
    static PORTAL_MEMO: std::cell::RefCell<Option<(String, Option<PortalIdentity>)>>;

    /// The user row the current HTTP request read last, by library and user
    /// id ([`request_user`]).
    static USER_MEMO: std::cell::RefCell<Option<((Uuid, i64), Option<bookclerk_library::UserRecord>)>>;
}

/// The auth test helpers, under the path the moved tests name them by.
#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A request that only reads asks for its user row once, whichever
    /// method it uses; one that writes sees every change at once.
    #[tokio::test]
    async fn only_requests_that_read_keep_their_user_row() {
        use tower::ServiceExt as _;
        let files = tempfile::tempdir().unwrap();
        let (_state, library) = crate::node_api::tests::test_state(&files).await;
        let user = library
            .create_user(bookclerk_library::UserRole::Owner, Some("Olive"), None)
            .await
            .unwrap();
        // Reads the row, changes it, and answers the name read after that.
        let handler = {
            let library = library.clone();
            move || async move {
                let first = request_user(&library, user.id).await.unwrap().unwrap();
                let next = format!("{}+", first.display_name.clone().unwrap_or_default());
                library
                    .set_user_display_name(user.id, Some(&next))
                    .await
                    .unwrap();
                let second = request_user(&library, user.id).await.unwrap().unwrap();
                if first.display_name == second.display_name {
                    "kept"
                } else {
                    "read again"
                }
            }
        };
        let app = axum::Router::new()
            .fallback(handler)
            .layer(axum::middleware::from_fn(with_request_memo));
        for (method, path, expected) in [
            ("GET", "/api/library/works", "kept"),
            ("POST", "/api/discover/taste/radar", "kept"),
            ("POST", "/api/discover/taste/radar/", "read again"),
            ("POST", "/api/jobs/scan", "read again"),
            ("DELETE", "/api/discover/taste/radar", "read again"),
        ] {
            let request = axum::http::Request::builder()
                .method(method)
                .uri(path)
                .body(axum::body::Body::empty())
                .unwrap();
            let response = app.clone().oneshot(request).await.unwrap();
            let body = axum::body::to_bytes(response.into_body(), 64)
                .await
                .unwrap();
            assert_eq!(body, expected.as_bytes(), "{method} {path}");
        }
    }

    /// An attempt from before a reload that raised the cap lifts a lockout
    /// that needed it, by the cap the lockout started at.
    #[tokio::test]
    async fn a_withdrawal_goes_by_the_cap_that_locked() {
        let old = OperatorAuthState::new(String::new(), 1, true, 3, 60);
        let mut new = OperatorAuthState::new(String::new(), 1, true, 5, 60);
        new.login_attempts = old.login_attempts.clone();
        let attempt = old.begin_login_attempt("client").await.expect("admitted");
        for _ in 0..4 {
            let _ = new.record_login_failure("client").await;
        }
        assert!(new.login_throttle_check("client").await.is_some());
        old.withdraw_login_attempt(&attempt).await;
        assert!(new.login_throttle_check("client").await.is_none());
    }

    /// A confirmation given up on half way still uses the code up and clears
    /// the count together.
    #[tokio::test]
    async fn a_dropped_confirmation_is_not_left_half_done() {
        let library = LibraryStore::from_connection(
            bookclerk_plugin_database_sqlite::open_memory()
                .await
                .expect("sqlite memory"),
        );
        let user = library
            .create_user(bookclerk_library::UserRole::Owner, Some("Morgan"), None)
            .await
            .expect("user")
            .id;
        let auth = OperatorAuthState::new(String::new(), 1, true, 5, 60);
        let confirm = || auth.use_confirming_code_step(&library, "confirm:7", user, 100);
        let counted = || async { auth.login_attempts.lock().await.contains_key("confirm:7") };
        let _ = auth.record_login_failure("confirm:7").await;
        {
            let _held = auth.login_attempts.lock().await;
            let wait = Duration::from_millis(200);
            assert!(tokio::time::timeout(wait, confirm()).await.is_err());
        }
        while counted().await {
            tokio::task::yield_now().await;
        }

        // A used code confirms nothing, so it clears nothing.
        let _ = auth.record_login_failure("confirm:7").await;
        assert!(!confirm().await.expect("checked"));
        assert!(counted().await);
    }
}
