//! The operator's recovery copy of the library key, from the web app.
//!
//! A key kept in the OS keychain is not in any file a backup picks up, so
//! the desktop window's first run asks its operator to save a recovery copy
//! (or skip it after a warning) and Settings reminds them until they do.
//! These routes are the web form of `bookclerk config master-key export`:
//!
//! - `GET /api/config/master-key` says where the key lives and what the
//!   operator recorded about a recovery copy of it.
//! - `POST /api/config/master-key/recovery-copy` answers a recovery copy,
//!   wrapped with a password from the body (never the URL).
//! - `PUT /api/config/master-key/recovery-copy/state` records that a copy
//!   was saved, or that the step was skipped.
//!
//! The operator token alone never answers the key. A key wrapped with the
//! auth password needs that password too, from anywhere. Any other key is
//! copied only on the computer that holds it: from the desktop window or a
//! direct loopback connection of an install without a reverse proxy.
//! Elsewhere, `bookclerk config master-key export` on the server makes the
//! copy.
//!
//! An Owner may read the status, so the web app can remind them to
//! elevate; making a copy or recording an answer needs the operator (or an
//! elevated Owner), since holding the key is the operator's (see the
//! owner-and-operator ADR).

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use zeroize::Zeroizing;

use bookclerk_config::Config;
use bookclerk_library::local_access::{RecoveryCopyRefusal, RecoveryCopyRule};
use bookclerk_library::{MasterKeyFormat, RecoveryCopyChoice, RecoveryCopyState};

use crate::api::AppState;
use crate::auth::{is_direct_loopback_handoff, json_auth_error, too_many_requests, LoginThrottled};
use crate::http_error::ErrorDetail;
use crate::openapi::{Access, RouteGroup};

/// The status group (the operator or an Owner), then the copy and answer
/// group (the operator only).
// Out of line so it is optimized apart from `api::route_groups`.
#[inline(never)]
#[doc(hidden)]
pub fn route_groups() -> Vec<RouteGroup> {
    use utoipa_axum::{router::OpenApiRouter, routes};
    let read = OpenApiRouter::new().routes(routes!(get_master_key_status));
    let write = OpenApiRouter::new()
        .routes(routes!(post_recovery_copy))
        .routes(routes!(put_recovery_copy_state));
    vec![
        RouteGroup::new(read, Access::OperatorOrOwner),
        RouteGroup::new(write, Access::Operator),
    ]
}

/// The shortest recovery password the web app accepts, in characters.
///
/// The copy is an offline Argon2id envelope: whoever holds the file can
/// guess at its password forever, so a short one is refused.
#[doc(hidden)]
pub const MIN_RECOVERY_PASSWORD_CHARS: usize = 12;

/// Where this install keeps its key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[doc(hidden)]
pub enum MasterKeyStore {
    /// In `master.key`, unwrapped (`BCK1`).
    File,
    /// In `master.key`, wrapped with the auth password (`BCK2`).
    PasswordFile,
    /// In the OS keychain; `master.key` only names the item (`BCK3`).
    Keychain,
    /// Sealed with `systemd-creds` (TPM2 or the host key); `master.key`
    /// only names the credential (`BCK4`).
    SystemdCreds,
}

/// What the operator recorded about a recovery copy of the key in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[doc(hidden)]
pub enum RecoveryCopyAnswer {
    /// Nothing recorded for this key yet.
    Unrecorded,
    /// The operator saved a recovery copy.
    Saved,
    /// The operator skipped saving one, after a warning.
    Skipped,
}

/// `GET /api/config/master-key` and the `PUT` answer.
#[derive(Debug, Serialize, ToSchema)]
#[doc(hidden)]
pub struct MasterKeyStatus {
    /// Where the key lives.
    store: MasterKeyStore,
    /// What the operator recorded about a recovery copy of this key. A
    /// record for an earlier key (since restored or replaced) reads as
    /// `unrecorded`.
    pub recovery_copy: RecoveryCopyAnswer,
    /// When that was recorded (RFC 3339, UTC); absent when `unrecorded`.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "2026-11-21T09:30:00+00:00")]
    pub recorded_at: Option<String>,
    /// Whether the web app should remind the operator to save a copy: the
    /// key is in the OS keychain or sealed with `systemd-creds` (so backups
    /// of the files directory don't include it) and no copy was recorded as
    /// saved.
    #[schema(example = true)]
    pub needs_recovery_copy: bool,
    /// What `POST …/recovery-copy` needs beside the operator's sign-in, seen
    /// from this caller.
    pub recovery_copy_needs: RecoveryCopyNeeds,
}

/// What stands between this caller and a recovery copy, beside being the
/// operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[doc(hidden)]
pub enum RecoveryCopyNeeds {
    /// Nothing: the caller is on the computer that holds the key.
    Nothing,
    /// The auth password that wraps `master.key`, as `auth_password`.
    AuthPassword,
    /// To be on the computer that holds the key; this caller is not.
    ThisComputer,
}

impl RecoveryCopyNeeds {
    /// Decides for a key in `store` and a caller who is (`here`) or is not
    /// on the computer that holds it.
    #[must_use]
    pub fn of(store: MasterKeyStore, here: bool) -> Self {
        match Self::rule(store, here) {
            RecoveryCopyRule::Nothing => Self::Nothing,
            RecoveryCopyRule::AuthPassword => Self::AuthPassword,
            RecoveryCopyRule::ThisComputer => Self::ThisComputer,
        }
    }

    /// The rule behind [`Self::of`], which the copy itself is checked with.
    fn rule(store: MasterKeyStore, here: bool) -> RecoveryCopyRule {
        let wrapped = match store {
            MasterKeyStore::PasswordFile => true,
            MasterKeyStore::File | MasterKeyStore::Keychain | MasterKeyStore::SystemdCreds => false,
        };
        RecoveryCopyRule::of(wrapped, here)
    }
}

/// The sign-in throttle bucket for wrong auth passwords: one for the
/// install, whoever sends them.
const AUTH_PASSWORD_THROTTLE_KEY: &str = "auth-password";

/// Whether a request comes from the computer the daemon runs on: the desktop
/// window, or a direct loopback connection.
///
/// A proxy on this computer connects from loopback too, and one that adds no
/// forwarding headers and rewrites `Host` looks like a local browser. So
/// where the configuration says that there is one, no connection counts.
fn is_here(
    config: &Config,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: &HeaderMap,
) -> bool {
    bookclerkd_core::embedded::in_window()
        || (!has_proxy(config)
            && peer.is_some_and(|Extension(ConnectInfo(addr))| {
                is_direct_loopback_handoff(addr, headers)
            }))
}

/// Whether the configuration names a reverse proxy: trusted proxies, or a
/// public origin that is not this computer's own loopback.
fn has_proxy(config: &Config) -> bool {
    let trusts_one = config
        .daemon
        .trusted_proxies
        .iter()
        .any(|entry| !entry.trim().is_empty());
    trusts_one
        || config
            .integrations
            .effective_public_origin()
            .is_some_and(|origin| !is_loopback_origin(origin.trim()))
}

/// Whether `origin` is on `localhost` or a loopback address.
fn is_loopback_origin(origin: &str) -> bool {
    url::Url::parse(origin).is_ok_and(|url| match url.host() {
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    })
}

/// `POST /api/config/master-key/recovery-copy` body.
#[derive(Deserialize, ToSchema)]
#[doc(hidden)]
pub struct RecoveryCopyRequest {
    /// The password the copy is wrapped with: at least 12 characters. Keep
    /// it apart from the copy; without it the copy can't be restored.
    #[schema(example = "correct horse battery staple")]
    pub password: String,
    /// The auth password that wraps `master.key` today. Needed when `store`
    /// is `password_file`, ignored otherwise.
    #[serde(default)]
    #[schema(example = "a password from the server's configuration")]
    pub auth_password: Option<String>,
}

impl std::fmt::Debug for RecoveryCopyRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecoveryCopyRequest")
            .field("password", &"<redacted>")
            .field(
                "auth_password",
                &self.auth_password.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

/// `PUT /api/config/master-key/recovery-copy/state` body.
#[derive(Debug, Deserialize, ToSchema)]
#[doc(hidden)]
pub struct RecoveryCopyStateRequest {
    /// What the operator did.
    pub state: RecoveryCopyChoiceBody,
}

/// What the operator did about a recovery copy.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
#[doc(hidden)]
pub enum RecoveryCopyChoiceBody {
    /// Saved a recovery copy.
    Saved,
    /// Skipped saving one, after the warning.
    Skipped,
}

impl From<RecoveryCopyChoiceBody> for RecoveryCopyChoice {
    fn from(body: RecoveryCopyChoiceBody) -> Self {
        match body {
            RecoveryCopyChoiceBody::Saved => Self::Saved,
            RecoveryCopyChoiceBody::Skipped => Self::Skipped,
        }
    }
}

/// A `500` with the `master_key_failed` slug and `detail`.
#[doc(hidden)]
pub fn failed(detail: impl std::fmt::Display) -> Response {
    tracing::warn!("master key request failed: {detail}");
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(ErrorDetail::new("master_key_failed", detail.to_string())),
    )
        .into_response()
}

/// Builds the status for the key in use in `files_dir`, for a caller who is
/// (`here`) or is not on this computer.
///
/// # Errors
///
/// Returns the failure's message when `master.key` can't be inspected or the
/// key in use can't be read.
#[doc(hidden)]
pub fn status_for(files_dir: &Path, here: bool) -> Result<MasterKeyStatus, String> {
    let store = store_in(files_dir)?;
    // The key in use, from the process cache: no keychain read or Argon2id
    // unwrap per request.
    let key =
        bookclerk_library::require_master_key(Some(files_dir)).map_err(|err| err.to_string())?;
    Ok(status_from(
        store,
        bookclerk_library::recovery_copy_state(files_dir, &key),
        here,
    ))
}

/// Where the install in `files_dir` keeps its key.
///
/// # Errors
///
/// Returns the failure's message when there is no `master.key` or it can't
/// be inspected.
fn store_in(files_dir: &Path) -> Result<MasterKeyStore, String> {
    Ok(match bookclerk_library::inspect_master_key(files_dir) {
        Ok(Some(MasterKeyFormat::Raw)) => MasterKeyStore::File,
        Ok(Some(MasterKeyFormat::Wrapped)) => MasterKeyStore::PasswordFile,
        Ok(Some(MasterKeyFormat::Keychain)) => MasterKeyStore::Keychain,
        Ok(Some(MasterKeyFormat::SystemdCreds)) => MasterKeyStore::SystemdCreds,
        Ok(None) => return Err("this install has no master.key".into()),
        Err(err) => return Err(err.to_string()),
    })
}

/// The status for a key in `store` whose recorded answer is `state`, for a
/// caller who is (`here`) or is not on this computer.
#[doc(hidden)]
pub fn status_from(store: MasterKeyStore, state: RecoveryCopyState, here: bool) -> MasterKeyStatus {
    let (recovery_copy, recorded_at) = match state {
        RecoveryCopyState::Unrecorded => (RecoveryCopyAnswer::Unrecorded, None),
        RecoveryCopyState::Recorded {
            choice,
            recorded_at,
        } => {
            let answer = match choice {
                RecoveryCopyChoice::Saved => RecoveryCopyAnswer::Saved,
                RecoveryCopyChoice::Skipped => RecoveryCopyAnswer::Skipped,
            };
            let at = chrono::DateTime::from_timestamp(recorded_at, 0).map(|at| at.to_rfc3339());
            (answer, at)
        }
    };
    MasterKeyStatus {
        store,
        recovery_copy,
        recorded_at,
        needs_recovery_copy: matches!(
            store,
            MasterKeyStore::Keychain | MasterKeyStore::SystemdCreds
        ) && recovery_copy != RecoveryCopyAnswer::Saved,
        recovery_copy_needs: RecoveryCopyNeeds::of(store, here),
    }
}

/// `GET /api/config/master-key`.
#[utoipa::path(
    get,
    path = "/api/config/master-key",
    responses(
        (status = 200, description = "Where the key lives and what was recorded about a recovery copy.", body = MasterKeyStatus, example = json!({"store": "keychain", "recovery_copy": "skipped", "recorded_at": "2026-11-21T09:30:00+00:00", "needs_recovery_copy": true, "recovery_copy_needs": "nothing"})),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller is neither the operator nor an Owner (`forbidden`), or must enroll a second factor first (`mfa_enrollment_required`).", body = crate::http_error::ErrorJson, examples(
            ("forbidden" = (summary = "The caller is neither the operator nor an Owner.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
            ("mfa_enrollment_required" = (summary = "The Owner must enroll a second factor first.", value = json!({"error": "mfa_enrollment_required", "message": "This server requires a passkey or authenticator app. Set one up to continue, or log out and finish later.", "status": 403}))),
        )),
        (status = 500, description = "The key could not be read (`master_key_failed`).", body = ErrorDetail, example = json!({"error": "master_key_failed", "detail": "this install has no master.key"})),
    ),
)]
#[doc(hidden)]
pub async fn get_master_key_status(
    State(state): State<Arc<AppState>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
) -> Response {
    let (here, files_dir) = {
        let config = state.config.read().await;
        (
            is_here(&config, peer, &headers),
            config.paths().files_dir.clone(),
        )
    };
    match bookclerk_config::task::spawn_blocking(move || status_for(&files_dir, here)).await {
        Ok(Ok(status)) => Json(status).into_response(),
        Ok(Err(detail)) => failed(detail),
        Err(err) => failed(err),
    }
}

/// `POST /api/config/master-key/recovery-copy`.
#[utoipa::path(
    post,
    path = "/api/config/master-key/recovery-copy",
    request_body = RecoveryCopyRequest,
    responses(
        (status = 200, description = "The recovery copy: a `BCK2` envelope wrapped with the password, for `bookclerk config master-key import`. Sent as an attachment; nothing is recorded until `PUT …/state`.", content(
            (crate::openapi::BinaryBody = "application/octet-stream"),
        )),
        (status = 400, description = "The password is shorter than 12 characters (`password_too_short`).", body = ErrorDetail, example = json!({"error": "password_too_short", "detail": "a recovery password needs at least 12 characters"})),
        (status = 401, description = "The caller is not signed in as the operator."),
        (status = 403, description = "The session is impersonating a user, the caller is not on the computer that holds the key (`recovery_copy_not_here`), or the auth password that wraps it is missing or wrong (`auth_password_required`, `auth_password_wrong`).", body = crate::http_error::ErrorJson, examples(
            ("recovery_copy_not_here" = (summary = "The caller is not on this computer.", value = json!({"error": "recovery_copy_not_here", "message": "Make the copy on the computer Bookclerk runs on, or run `bookclerk config master-key export` there.", "status": 403}))),
            ("auth_password_required" = (summary = "The key is wrapped with the auth password.", value = json!({"error": "auth_password_required", "message": "This library's key is wrapped with the auth password; send that password too.", "status": 403}))),
        )),
        (status = 429, description = "Too many wrong auth passwords; retry after `Retry-After` seconds.", body = LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
        (status = 500, description = "The key could not be read or wrapped (`master_key_failed`).", body = ErrorDetail, example = json!({"error": "master_key_failed", "detail": "master key file /home/bookclerk/BookclerkFiles/master.key keeps the key in OS keychain item 6f1c…, which could not be read: the keychain is locked"})),
    ),
)]
#[doc(hidden)]
pub async fn post_recovery_copy(
    State(state): State<Arc<AppState>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(body): Json<RecoveryCopyRequest>,
) -> Response {
    let recovery = Zeroizing::new(body.password);
    let given = body.auth_password.map(Zeroizing::new);
    if recovery.trim().chars().count() < MIN_RECOVERY_PASSWORD_CHARS {
        return (
            StatusCode::BAD_REQUEST,
            Json(ErrorDetail::new(
                "password_too_short",
                format!(
                    "a recovery password needs at least {MIN_RECOVERY_PASSWORD_CHARS} characters"
                ),
            )),
        )
            .into_response();
    }
    let (here, files_dir, password) = {
        let cfg = state.config.read().await;
        (
            is_here(&cfg, peer, &headers),
            cfg.paths().files_dir.clone(),
            cfg.auth_password().map(Zeroizing::new),
        )
    };
    let store = match store_in(&files_dir) {
        Ok(store) => store,
        Err(detail) => return failed(detail),
    };
    let rule = RecoveryCopyNeeds::rule(store, here);
    if let Some(refusal) = refuse_recovery_copy(&state, rule, &given, &password).await {
        return refusal;
    }
    let made = bookclerk_config::task::spawn_blocking(move || {
        bookclerk_library::export_master_key(
            &files_dir,
            password.as_ref().map(|p| p.as_str()),
            &recovery,
        )
    })
    .await;
    match made {
        Ok(Ok(bytes)) => recovery_copy_response(bytes.to_vec()),
        Ok(Err(err)) => failed(err),
        Err(err) => failed(err),
    }
}

/// Refuses a caller who may not have a recovery copy.
///
/// Wrong auth passwords count in one sign-in throttle bucket for the
/// install.
///
/// # Arguments
///
/// * `rule` - What this caller has to show.
/// * `given` - The auth password the caller sent, if any.
/// * `in_use` - The auth password in use, if there is one.
///
/// # Returns
///
/// The refusal to answer with, or `None` when the caller may have the copy.
async fn refuse_recovery_copy(
    state: &AppState,
    rule: RecoveryCopyRule,
    given: &Option<Zeroizing<String>>,
    in_use: &Option<Zeroizing<String>>,
) -> Option<Response> {
    let auth = state.auth_snapshot().await;
    let asks_password = rule == RecoveryCopyRule::AuthPassword;
    if asks_password {
        if let Some(retry_after) = auth.login_throttle_check(AUTH_PASSWORD_THROTTLE_KEY).await {
            return Some(too_many_requests(retry_after));
        }
    }
    match rule.check(
        given.as_ref().map(|given| given.as_str()),
        in_use.as_ref().map(|in_use| in_use.as_str()),
    ) {
        Ok(()) => {
            if asks_password {
                auth.clear_login_failures(AUTH_PASSWORD_THROTTLE_KEY).await;
            }
            None
        }
        Err(RecoveryCopyRefusal::NotHere) => Some(json_auth_error(
            StatusCode::FORBIDDEN,
            "recovery_copy_not_here",
            "Make the copy on the computer Bookclerk runs on, or run `bookclerk config master-key export` there.",
        )),
        Err(RecoveryCopyRefusal::PasswordMissing) => Some(json_auth_error(
            StatusCode::FORBIDDEN,
            "auth_password_required",
            "This library's key is wrapped with the auth password; send that password too.",
        )),
        Err(RecoveryCopyRefusal::PasswordWrong) => Some(
            match auth.record_login_failure(AUTH_PASSWORD_THROTTLE_KEY).await {
                Some(retry_after) => too_many_requests(retry_after),
                None => json_auth_error(
                    StatusCode::FORBIDDEN,
                    "auth_password_wrong",
                    "That is not the auth password in use.",
                ),
            },
        ),
    }
}

/// The attachment response carrying `bytes`.
#[doc(hidden)]
pub fn recovery_copy_response(bytes: Vec<u8>) -> Response {
    let mut response = (StatusCode::OK, bytes).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        // The file name the web app suggests for a recovery copy.
        HeaderValue::from_static("attachment; filename=\"bookclerk-recovery-key.bck\""),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// `PUT /api/config/master-key/recovery-copy/state`.
#[utoipa::path(
    put,
    path = "/api/config/master-key/recovery-copy/state",
    request_body = RecoveryCopyStateRequest,
    responses(
        (status = 200, description = "The answer was recorded for the key in use.", body = MasterKeyStatus, example = json!({"store": "keychain", "recovery_copy": "saved", "recorded_at": "2026-11-21T09:30:00+00:00", "needs_recovery_copy": false, "recovery_copy_needs": "nothing"})),
        (status = 401, description = "The caller is not signed in as the operator."),
        (status = 403, description = "The session is impersonating a user."),
        (status = 500, description = "The key could not be read or the answer could not be written (`master_key_failed`).", body = ErrorDetail, example = json!({"error": "master_key_failed", "detail": "failed to write /home/bookclerk/BookclerkFiles/master-key-recovery.json: No space left on device (os error 28)"})),
    ),
)]
#[doc(hidden)]
pub async fn put_recovery_copy_state(
    State(state): State<Arc<AppState>>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(body): Json<RecoveryCopyStateRequest>,
) -> Response {
    let (here, files_dir) = {
        let config = state.config.read().await;
        (
            is_here(&config, peer, &headers),
            config.paths().files_dir.clone(),
        )
    };
    let choice = RecoveryCopyChoice::from(body.state);
    let recorded = bookclerk_config::task::spawn_blocking(move || {
        // Checked first, so nothing is recorded for a key the install lacks.
        let before = store_in(&files_dir)?;
        let key = bookclerk_library::require_master_key(Some(&files_dir))
            .map_err(|err| err.to_string())?;
        let state = bookclerk_library::record_recovery_copy(&files_dir, &key, choice)
            .map_err(|err| err.to_string())?;
        Ok::<_, String>(status_from(before, state, here))
    })
    .await;
    match recorded {
        Ok(Ok(status)) => Json(status).into_response(),
        Ok(Err(detail)) => failed(detail),
        Err(err) => failed(err),
    }
}
