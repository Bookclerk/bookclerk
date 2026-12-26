//! The second-factor policy every library session layer applies: whether
//! the host requires a passkey or TOTP, and whether a user who has not
//! enrolled one yet may use a route. Enrollment itself lives in the
//! daemon's `totp` and `passkeys` modules.

use bookclerk_library::LibraryStore;

use crate::api::AppState;

/// Whether this host requires a passkey or TOTP for password login.
#[doc(hidden)]
pub async fn require_second_factor(state: &AppState) -> bool {
    state.config.read().await.daemon.auth.require_second_factor
}

/// True for the routes a user who still has to enroll a second factor may
/// use: signing out, reading and editing their own account, and the
/// enrollment routes themselves. [`enrollment_blocks`] never refuses them,
/// and the OpenAPI document leaves the `mfa_enrollment_required` refusal
/// off them.
///
/// # Arguments
///
/// * `path` - The request path, as the router matched it.
#[doc(hidden)]
pub fn enrollment_exempt(path: &str) -> bool {
    path == "/api/auth/logout"
        || path == "/api/portal/logout"
        || path == "/api/auth/me"
        || path == "/api/auth/password"
        || path == "/api/preferences"
        || path.starts_with("/api/auth/totp")
        || path.starts_with("/api/auth/passkeys")
        || path == "/api/auth/recovery-codes"
        || path.starts_with("/api/auth/sessions")
        || path.starts_with("/api/auth/profile")
}

/// True when a portal caller must enroll TOTP or a passkey before using the library.
///
/// # Arguments
///
/// * `state` - Reads `daemon.auth.require_second_factor`.
/// * `library` - Counts passkeys / TOTP flag.
/// * `user_id` - First-party user on the portal session.
/// * `path` - Request path; enroll/logout routes are allowed.
#[doc(hidden)]
pub async fn enrollment_blocks(
    state: &AppState,
    library: &LibraryStore,
    user_id: i64,
    path: &str,
) -> bool {
    if !require_second_factor(state).await {
        return false;
    }
    if enrollment_exempt(path) {
        return false;
    }
    let Ok(Some(user)) = crate::auth::request_user(library, user_id).await else {
        return false;
    };
    if user.totp_enabled {
        return false;
    }
    library
        .count_webauthn_credentials(user_id)
        .await
        .unwrap_or(0)
        == 0
}
