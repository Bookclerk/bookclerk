//! Second-factor recovery codes (`docs/adr/notifications.md` decision 8,
//! `docs/server/sign-in.md#recovery-codes`).
//!
//! A patron gets ten single-use codes when they set up their first second
//! factor (an authenticator app or a passkey), shown once in the answer to
//! that enrollment. They can see how many are left and make a new set,
//! which replaces the old one. A code finishes a password reset in place
//! of the authenticator code or passkey (`crate::password_reset`); the
//! codes go in the same write that removes the account's last second
//! factor.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use bookclerk_library::recovery_code::RecoveryCode;
use bookclerk_library::{LibraryStore, RecoveryCodeIssue};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::api::AppState;
use crate::auth::{require_portal_identity, require_recent_portal_reauth, CallerRefusal};
use crate::openapi::{Access, RouteGroup};

/// The recovery-code routes: each resolves the caller's own session in
/// its handler.
///
/// # Returns
///
/// One group of routes for the signed-in user.
#[inline(never)]
#[doc(hidden)]
pub fn route_groups() -> Vec<RouteGroup> {
    let own = OpenApiRouter::new().routes(routes!(get_recovery_codes, post_recovery_codes));
    vec![RouteGroup::new(own, Access::Public)]
}

/// How many recovery codes the caller has left.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct RecoveryCodeStatus {
    /// Unused codes; 0 when the caller has no second factor.
    #[schema(example = 8)]
    remaining: u64,
}

/// A new set of recovery codes, shown this once.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct RecoveryCodeSet {
    /// Ten single-use codes, each four groups of four letters and digits.
    /// They are never shown again; a new set replaces them.
    #[schema(example = json!(["7K3M-Q9TB-2XWD-HF6P", "M4RE-8N2V-TQ7K-ZC3J"]))]
    codes: Vec<String>,
}

/// The body of `POST /api/auth/recovery-codes`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = RecoveryCodesReauthBody)]
#[doc(hidden)]
pub struct ReauthBody {
    /// The caller's password, needed when their sign-in is older than
    /// fifteen minutes.
    #[serde(default)]
    #[schema(example = "correct horse battery staple")]
    pub current_password: Option<String>,
}

/// The display form of each code in `codes`.
#[doc(hidden)]
pub fn shown(codes: &[RecoveryCode]) -> Vec<String> {
    codes
        .iter()
        .map(|code| code.display().to_string())
        .collect()
}

/// Issues the set a user's first second factor comes with, when they have
/// no codes yet.
///
/// # Arguments
///
/// * `library` - The library to store the set in.
/// * `user_id` - The user who just set up a second factor.
///
/// # Returns
///
/// The codes to show once, or `None` when the user already had codes, no
/// longer has a second factor, or the set could not be stored (logged;
/// the patron can make a set from Settings).
#[doc(hidden)]
pub async fn issue_first_set(library: &LibraryStore, user_id: i64) -> Option<Vec<String>> {
    let codes = RecoveryCode::generate_set();
    match library
        .issue_recovery_codes(user_id, &codes, RecoveryCodeIssue::First, Utc::now())
        .await
    {
        Ok(true) => Some(shown(&codes)),
        Ok(false) => None,
        Err(err) => {
            tracing::warn!(user_id, error = %err, "could not store recovery codes");
            None
        }
    }
}

/// The signed-in user's id.
///
/// # Errors
///
/// 401 when nobody is signed in, and the session-check 503 when the
/// session could not be checked.
#[doc(hidden)]
pub async fn caller(state: &AppState, headers: &HeaderMap) -> Result<i64, CallerRefusal> {
    let library = state.library_snapshot().await;
    let identity = require_portal_identity(&library, headers).await?;
    Ok(identity.user_id.ok_or(StatusCode::UNAUTHORIZED)?)
}

/// How many recovery codes the caller has left.
///
/// Access: any signed-in user, for their own account.
///
/// # Errors
///
/// Returns the caller refusal (`401`, or `403` when the caller is known but not allowed), or the failure status it carries, when the request is not served.
#[utoipa::path(
    get,
    path = "/api/auth/recovery-codes",
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "How many unused codes the caller has.", body = RecoveryCodeStatus),
        (status = 401, description = "The caller is not signed in."),
        (status = 500, description = "The library could not be read."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[doc(hidden)]
pub async fn get_recovery_codes(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<RecoveryCodeStatus>, CallerRefusal> {
    let user_id = caller(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let remaining = library
        .count_recovery_codes(user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(RecoveryCodeStatus { remaining }))
}

/// Makes a new set of ten recovery codes, replacing the caller's current
/// set, and shows it this once.
///
/// Access: any signed-in user with a second factor, for their own account;
/// a sign-in older than fifteen minutes must send `current_password`.
///
/// # Errors
///
/// Returns the caller refusal (`401`, or `403` when the caller is known but not allowed), or the failure status it carries, when the request is not served.
#[utoipa::path(
    post,
    path = "/api/auth/recovery-codes",
    request_body = ReauthBody,
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "The new set; the old codes no longer work.", body = RecoveryCodeSet),
        (status = 401, description = "The caller is not signed in, or the session is older than fifteen minutes and `current_password` is missing or wrong."),
        (status = 409, description = "The caller has no authenticator app or passkey, so recovery codes have nothing to stand in for."),
        (status = 429, description = "Too many wrong `current_password` attempts for this account; try again after the lockout."),
        (status = 500, description = "The codes could not be hashed or stored."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[doc(hidden)]
pub async fn post_recovery_codes(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<ReauthBody>,
) -> Result<Json<RecoveryCodeSet>, CallerRefusal> {
    let user_id = caller(&state, &headers).await?;
    require_recent_portal_reauth(&state, &headers, user_id, body.current_password.as_deref())
        .await?;
    let library = state.library_snapshot().await;
    let codes = RecoveryCode::generate_set();
    let stored = library
        .issue_recovery_codes(user_id, &codes, RecoveryCodeIssue::Replace, Utc::now())
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    if !stored {
        return Err(StatusCode::CONFLICT.into());
    }
    Ok(Json(RecoveryCodeSet {
        codes: shown(&codes),
    }))
}
