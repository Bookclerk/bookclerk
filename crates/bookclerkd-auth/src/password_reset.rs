//! Self-service password reset (`docs/adr/notifications.md` decision 7,
//! `docs/server/notifications.md#password-reset`).
//!
//! A patron who forgot their password asks for a link by address. The
//! request always answers `202` with the same body and its work runs in a
//! job, so neither the answer nor its timing says whether an account has
//! the address. A link goes only to a verified address, works once and
//! for 30 minutes, and a new one voids the last. The password stays until
//! the link is used, so asking for links cannot lock anyone out.
//!
//! Using the link asks for the account's second factor when it has one
//! (an authenticator code, otherwise a passkey), then sets the password,
//! signs every device out and mails a password-changed notice. The flow
//! is off until account mail is ready and a test message through its
//! notifier was delivered. Requests and link checks count toward the
//! client's sign-in throttle.

use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_library::notifications::{
    PasswordResetAsk, PasswordResetFinish, PasswordResetLink, PasswordResetRecovery,
    PasswordResetToken, ResetSecondFactor,
};
use bookclerk_library::{
    check_recovery_code, hash_new_password, LibraryStore, UserRecord, UserStatus,
};
use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::account_mail::ResetRequest;
use crate::api::AppState;
use crate::auth::{json_auth_error, too_many_requests, ClientIp};
use crate::openapi::{Access, RouteGroup};
use crate::totp::check_admitted_code;
use bookclerkd_core::account_throttle::{
    release_code_step, AccountRefusal, SignInAccount, SignInStep,
};

/// The WebAuthn challenge kind of a reset's passkey step.
#[doc(hidden)]
pub const RESET_PASSKEY_KIND: &str = "password_reset";

/// The answer to a link that does not work, whatever the reason.
#[doc(hidden)]
pub const INVALID_LINK: &str = "This reset link is invalid or has expired. Ask for a new one.";

/// The public password-reset routes.
///
/// # Returns
///
/// One public group: the link is the proof, so no sign-in is needed.
#[inline(never)]
#[doc(hidden)]
pub fn route_groups() -> Vec<RouteGroup> {
    let public = OpenApiRouter::new()
        .routes(routes!(get_password_reset, post_password_reset))
        .routes(routes!(post_password_reset_check))
        .routes(routes!(post_password_reset_passkey))
        .routes(routes!(post_password_reset_finish))
        .routes(routes!(post_password_reset_recovery));
    vec![RouteGroup::new(public, Access::Public)]
}

/// Whether self-service password reset is on.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct PasswordResetAvailability {
    /// True when the sign-in page may offer "Forgot password": account
    /// mail is set up and a test message through it was delivered.
    #[schema(example = true)]
    available: bool,
}

/// The answer to a reset request, the same whether or not an account has
/// the address.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct PasswordResetAccepted {
    /// Always true.
    #[schema(example = true)]
    accepted: bool,
}

/// The second factor a reset link asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[doc(hidden)]
pub enum ResetFactor {
    /// The account has no second factor.
    None,
    /// An authenticator-app code (`totp_code` in the finish body).
    Totp,
    /// A passkey: begin with `POST /api/auth/password-reset/passkey`.
    Passkey,
}

impl ResetFactor {
    /// The same factor as the store's redemption guard checks it.
    pub fn stored(self) -> bookclerk_library::notifications::PasswordResetFactor {
        match self {
            Self::None => bookclerk_library::notifications::PasswordResetFactor::None,
            Self::Totp => bookclerk_library::notifications::PasswordResetFactor::Totp,
            Self::Passkey => bookclerk_library::notifications::PasswordResetFactor::Passkey,
        }
    }
}

/// What a working reset link needs to finish.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct PasswordResetLinkState {
    /// The second factor the finish step asks for.
    second_factor: ResetFactor,
    /// Whether the account has an unused recovery code, which the finish
    /// step takes (`recovery_code`) in place of `second_factor`.
    #[schema(example = true)]
    recovery_code: bool,
    /// For an account with a second factor, the days a recovery started
    /// from this link (`POST /api/auth/password-reset/recovery`) waits
    /// before it completes on its own; `null` when only an
    /// administrator's approval completes it, or when the account has no
    /// second factor.
    #[schema(example = 3)]
    recovery_delay_days: Option<u32>,
}

/// The answer to a started recovery.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct PasswordResetRecoveryStarted {
    /// Always true.
    #[schema(example = true)]
    ok: bool,
    /// When the recovery becomes due to complete on its own unless it is
    /// cancelled. From then on a sweep (they run every minute) may
    /// complete it, while the account is enabled and still has the
    /// verified address the recovery started from; it may stay pending
    /// after this time. `null` when it waits for an administrator's
    /// approval.
    #[schema(example = "2026-11-29T09:30:00Z")]
    completes_at: Option<DateTime<Utc>>,
}

/// The body of `POST /api/auth/password-reset/recovery`.
#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)] // Documents the body; the route reads `PasswordResetRecovery`.
pub(crate) struct PasswordResetRecoveryBody {
    /// The token from the link: 64 lowercase hex characters.
    #[schema(
        example = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
        pattern = "^[0-9a-f]{64}$",
        min_length = 64,
        max_length = 64
    )]
    token: String,
    /// The password the recovery sets when it completes: at least 8
    /// characters and at most 1024 bytes, not blank. Used exactly as sent.
    #[schema(example = "new horse battery staple")]
    password: String,
}

/// The answer to a finished reset.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct PasswordResetDone {
    /// Always true.
    #[schema(example = true)]
    ok: bool,
    /// Sessions of the account that were signed out. Every session is
    /// signed out either way; the count is `null` in the rare case the
    /// database's reply was lost and a retry found the reset already done.
    #[schema(example = 2)]
    revoked_sessions: Option<u64>,
}

/// The body of `POST /api/auth/password-reset`.
#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)] // Documents the body; the route reads `PasswordResetAsk`.
pub(crate) struct PasswordResetAskBody {
    /// The address to send a link to.
    #[schema(example = "dana@example.com")]
    email: String,
}

/// The body of `POST /api/auth/password-reset/check` and
/// `POST /api/auth/password-reset/passkey`.
#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)] // Documents the body; the routes read `PasswordResetLink`.
pub(crate) struct PasswordResetLinkBody {
    /// The token from the link: 64 lowercase hex characters.
    #[schema(example = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08")]
    token: String,
}

/// A passkey assertion in the finish body.
#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)] // Documents the body; the route reads `PasswordResetFinish`.
pub(crate) struct PasswordResetPasskeyBody {
    /// The challenge from `POST /api/auth/password-reset/passkey`.
    #[schema(example = "2c7e4f0a-9b1d-4e3c-a5f6-7d8e9f0a1b2c")]
    challenge_id: String,
    /// The `PublicKeyCredential` from `navigator.credentials.get()`.
    #[schema(schema_with = crate::passkeys::assertion_schema)]
    credential: serde_json::Value,
}

/// The body of `POST /api/auth/password-reset/finish`.
#[derive(Debug, serde::Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)] // Documents the body; the route reads `PasswordResetFinish`.
pub(crate) struct PasswordResetFinishBody {
    /// The token from the link: 64 lowercase hex characters.
    #[schema(example = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08")]
    token: String,
    /// The new password: at least 8 characters and at most 1024 bytes, not
    /// blank. Used exactly as sent.
    #[schema(example = "new horse battery staple")]
    password: String,
    /// Six-digit authenticator code, when the link asks for `totp`.
    #[schema(example = "492817")]
    totp_code: Option<String>,
    /// Passkey assertion, when the link asks for `passkey`.
    passkey: Option<PasswordResetPasskeyBody>,
    /// One of the account's recovery codes, in place of the authenticator
    /// code or passkey: 16 letters and digits, case, spaces and hyphens
    /// ignored. Finishing with one also removes the account's
    /// authenticator, passkeys and other codes.
    #[schema(example = "7K3M-Q9TB-2XWD-HF6P")]
    recovery_code: Option<String>,
}

/// The `400` for a link that does not work: unknown, used, expired, for
/// an address the account no longer has verified, or for a disabled
/// account. A malformed body gets `bad_request` instead.
#[doc(hidden)]
pub fn invalid_link() -> Response {
    json_auth_error(StatusCode::BAD_REQUEST, "invalid_link", INVALID_LINK)
}

/// The answer to a body the JSON extractor refused: `415` without the JSON
/// content type, otherwise `400`.
#[doc(hidden)]
pub fn refused(rejection: &JsonRejection) -> Response {
    match rejection {
        JsonRejection::MissingJsonContentType(_) => json_auth_error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            "Send the body with Content-Type: application/json.",
        ),
        _ => json_auth_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "The request body is not valid.",
        ),
    }
}

/// The answer when the notification queue is full: nothing was queued, so
/// the patron should ask again shortly. It is the same for every address.
#[doc(hidden)]
pub fn busy() -> Response {
    let mut response = json_auth_error(
        StatusCode::SERVICE_UNAVAILABLE,
        "busy",
        "The library is busy. Ask again in a minute.",
    );
    response.headers_mut().insert(
        axum::http::header::RETRY_AFTER,
        axum::http::HeaderValue::from_static("60"),
    );
    response
}

/// The `500` for a library that could not be read or written.
#[doc(hidden)]
pub fn unavailable() -> Response {
    json_auth_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal_error",
        "The library could not be read or changed.",
    )
}

/// The account count an authenticator code entered to finish a reset goes to.
const CODE_STEP: SignInStep = SignInStep::ResetSecondFactor;

/// The client's throttle key for asking for links. It is separate from
/// [`throttle_key`], so asking for several links cannot lock a patron out
/// of the link that arrives.
#[doc(hidden)]
pub fn ask_throttle_key(client: &str) -> String {
    format!("password-reset-ask:{client}")
}

/// The client's throttle key for link checks, passkey challenges and
/// finishing.
#[doc(hidden)]
pub fn throttle_key(client: &str) -> String {
    format!("password-reset:{client}")
}

/// The second factor `user` must show to finish a reset.
///
/// # Errors
///
/// An error when the user's passkeys cannot be counted.
#[doc(hidden)]
pub async fn factor_for(
    library: &LibraryStore,
    user: &UserRecord,
) -> bookclerk_library::Result<ResetFactor> {
    if user.totp_enabled {
        return Ok(ResetFactor::Totp);
    }
    Ok(if library.count_webauthn_credentials(user.id).await? > 0 {
        ResetFactor::Passkey
    } else {
        ResetFactor::None
    })
}

/// The enabled user a working link is for; `None` for a link that does
/// not work or a disabled user.
///
/// # Errors
///
/// An error when the library cannot be read.
#[doc(hidden)]
pub async fn link_user(
    library: &LibraryStore,
    token: &PasswordResetToken,
) -> bookclerk_library::Result<Option<UserRecord>> {
    let Some(user_id) = library.password_reset_user(token, Utc::now()).await? else {
        return Ok(None);
    };
    Ok(library
        .get_user(user_id)
        .await?
        .filter(|user| !matches!(user.status, UserStatus::Disabled)))
}

/// Whether self-service password reset is on, for the sign-in page.
///
/// Access: anyone.
#[utoipa::path(
    get,
    path = "/api/auth/password-reset",
    responses(
        (status = 200, description = "Whether the sign-in page may offer a reset.", body = PasswordResetAvailability),
        (status = 500, description = "The library or the plugin catalog could not be read."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn get_password_reset(
    State(state): State<Arc<AppState>>,
) -> Result<Json<PasswordResetAvailability>, axum::response::ErrorResponse> {
    let library = state.library_snapshot().await;
    let available = crate::account_mail::reset_available(&state, &library).await?;
    Ok(Json(PasswordResetAvailability { available }))
}

/// Asks for a password-reset link. When an enabled account has the
/// address verified, a link that works once for 30 minutes is mailed to
/// it, at most one every five minutes. The answer and its timing are the
/// same whether or not an account has the address.
///
/// Access: anyone; each request counts toward a per-client limit of its
/// own, separate from the one link checks use.
#[utoipa::path(
    post,
    path = "/api/auth/password-reset",
    request_body = PasswordResetAskBody,
    responses(
        (status = 202, description = "Accepted; a link is mailed when an account has the address verified.", body = PasswordResetAccepted),
        (status = 400, description = "The body is not one object whose only key is a valid `email`.", body = crate::http_error::ErrorJson),
        (status = 409, description = "Self-service reset is not set up (`reset_unavailable`).", body = crate::http_error::ErrorJson, example = json!({"error": "reset_unavailable", "message": "Password reset by email is not set up. Ask an administrator.", "status": 409})),
        (status = 415, description = "The body is not sent as `application/json`.", body = crate::http_error::ErrorJson),
        (status = 429, description = "Too many requests from this client; retry after `Retry-After` seconds.", body = crate::auth::LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
        (status = 500, description = "The library could not be read or written.", body = crate::http_error::ErrorJson),
        (status = 503, description = "The notification queue is full, so nothing was queued (`busy`); ask again after `Retry-After` seconds. The answer is the same for every address.", body = crate::http_error::ErrorJson, headers(("Retry-After" = u64, description = "Seconds to wait before asking again.")), example = json!({"error": "busy", "message": "The library is busy. Ask again in a minute.", "status": 503})),
    ),
)]
#[doc(hidden)]
pub async fn post_password_reset(
    State(state): State<Arc<AppState>>,
    ClientIp(client): ClientIp,
    body: Result<Json<PasswordResetAsk>, JsonRejection>,
) -> Response {
    let auth = state.auth_snapshot().await;
    let key = ask_throttle_key(&client);
    if let Some(retry_after) = auth.login_throttle_check(&key).await {
        return too_many_requests(retry_after);
    }
    let body = match body {
        Ok(Json(body)) => body,
        Err(rejection) => return refused(&rejection),
    };
    let Ok(address) = body.validate() else {
        return json_auth_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "Enter a valid email address.",
        );
    };
    let _ = auth.record_login_failure(&key).await;
    match crate::account_mail::queue_reset_request(&state, &address).await {
        Ok(ResetRequest::Queued) => (
            StatusCode::ACCEPTED,
            Json(PasswordResetAccepted { accepted: true }),
        )
            .into_response(),
        Ok(ResetRequest::Busy) => busy(),
        Ok(ResetRequest::Off) => json_auth_error(
            StatusCode::CONFLICT,
            "reset_unavailable",
            "Password reset by email is not set up. Ask an administrator.",
        ),
        Err(_) => unavailable(),
    }
}

/// Checks a reset link without using it, and says which second factor
/// finishing it asks for.
///
/// Access: anyone holding the link; a link that does not work counts
/// toward the client's sign-in throttle.
#[utoipa::path(
    post,
    path = "/api/auth/password-reset/check",
    request_body = PasswordResetLinkBody,
    responses(
        (status = 200, description = "The link works.", body = PasswordResetLinkState),
        (status = 400, description = "`bad_request` when the body is not one object whose only key is `token`; `invalid_link` when the link is unknown, used, expired, for an address the account no longer has verified, or for a disabled account.", body = crate::http_error::ErrorJson, example = json!({"error": "invalid_link", "message": "This reset link is invalid or has expired. Ask for a new one.", "status": 400})),
        (status = 415, description = "The body is not sent as `application/json`.", body = crate::http_error::ErrorJson),
        (status = 429, description = "Too many failed attempts from this client; retry after `Retry-After` seconds.", body = crate::auth::LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
        (status = 500, description = "The library could not be read.", body = crate::http_error::ErrorJson),
    ),
)]
#[doc(hidden)]
pub async fn post_password_reset_check(
    State(state): State<Arc<AppState>>,
    ClientIp(client): ClientIp,
    body: Result<Json<PasswordResetLink>, JsonRejection>,
) -> Response {
    let auth = state.auth_snapshot().await;
    let key = throttle_key(&client);
    if let Some(retry_after) = auth.login_throttle_check(&key).await {
        return too_many_requests(retry_after);
    }
    let token = match body {
        Ok(Json(body)) => body.validate(),
        Err(rejection) => return refused(&rejection),
    };
    let library = state.library_snapshot().await;
    let user = match token {
        Ok(token) => match link_user(&library, &token).await {
            Ok(user) => user,
            Err(_) => return unavailable(),
        },
        Err(_) => None,
    };
    let Some(user) = user else {
        let _ = auth.record_login_failure(&key).await;
        return invalid_link();
    };
    let second_factor = match factor_for(&library, &user).await {
        Ok(second_factor) => second_factor,
        Err(_) => return unavailable(),
    };
    let (recovery_code, recovery_delay_days) = match second_factor {
        ResetFactor::None => (false, None),
        ResetFactor::Totp | ResetFactor::Passkey => {
            let remaining = match library.count_recovery_codes(user.id).await {
                Ok(remaining) => remaining,
                Err(_) => return unavailable(),
            };
            let policy = match library.recovery_policy().await {
                Ok(policy) => policy,
                Err(_) => return unavailable(),
            };
            let days = policy
                .delay_for(user.role)
                .and_then(|delay| u32::try_from(delay.num_days()).ok());
            (remaining > 0, days)
        }
    };
    Json(PasswordResetLinkState {
        second_factor,
        recovery_code,
        recovery_delay_days,
    })
    .into_response()
}

/// Begins the passkey step of a reset, for an account whose link asks for
/// a passkey. The challenge works once, for five minutes.
///
/// Access: anyone holding the link.
#[utoipa::path(
    post,
    path = "/api/auth/password-reset/passkey",
    request_body = PasswordResetLinkBody,
    responses(
        (status = 200, description = "WebAuthn request options for the account's passkeys.", body = crate::passkeys::PasskeyRequestOptions),
        (status = 400, description = "`bad_request` when the body is not one object whose only key is `token`; `invalid_link` when the link does not work; or the daemon's origin is not a valid WebAuthn relying party.", body = crate::http_error::ErrorJson, example = json!({"error": "invalid_link", "message": "This reset link is invalid or has expired. Ask for a new one.", "status": 400})),
        (status = 409, description = "The link does not ask for a passkey (`passkey_not_needed`).", body = crate::http_error::ErrorJson),
        (status = 415, description = "The body is not sent as `application/json`.", body = crate::http_error::ErrorJson),
        (status = 429, description = "Too many failed attempts from this client; retry after `Retry-After` seconds.", body = crate::auth::LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
        (status = 500, description = "The library could not be read, or the challenge could not be stored.", body = crate::http_error::ErrorJson),
    ),
)]
#[doc(hidden)]
pub async fn post_password_reset_passkey(
    State(state): State<Arc<AppState>>,
    ClientIp(client): ClientIp,
    headers: HeaderMap,
    body: Result<Json<PasswordResetLink>, JsonRejection>,
) -> Response {
    let auth = state.auth_snapshot().await;
    let key = throttle_key(&client);
    if let Some(retry_after) = auth.login_throttle_check(&key).await {
        return too_many_requests(retry_after);
    }
    let token = match body {
        Ok(Json(body)) => body.validate(),
        Err(rejection) => return refused(&rejection),
    };
    let library = state.library_snapshot().await;
    let user = match token {
        Ok(token) => match link_user(&library, &token).await {
            Ok(user) => user,
            Err(_) => return unavailable(),
        },
        Err(_) => None,
    };
    let Some(user) = user else {
        let _ = auth.record_login_failure(&key).await;
        return invalid_link();
    };
    match factor_for(&library, &user).await {
        Ok(ResetFactor::Passkey) => {}
        Ok(ResetFactor::None | ResetFactor::Totp) => {
            return json_auth_error(
                StatusCode::CONFLICT,
                "passkey_not_needed",
                "This reset does not ask for a passkey.",
            )
        }
        Err(_) => return unavailable(),
    }
    match crate::passkeys::begin_step_up(&state, &headers, user.id, RESET_PASSKEY_KIND).await {
        Ok(options) => options.into_response(),
        Err(StatusCode::BAD_REQUEST) => json_auth_error(
            StatusCode::BAD_REQUEST,
            "bad_origin",
            "The library's address is not a valid passkey origin. Set its public address.",
        ),
        Err(StatusCode::NOT_FOUND) => json_auth_error(
            StatusCode::CONFLICT,
            "passkey_not_needed",
            "This reset does not ask for a passkey.",
        ),
        Err(_) => unavailable(),
    }
}

/// The refusal of a second factor of another kind than the account asks
/// for, or of none where it asks for one.
///
/// # Arguments
///
/// * `required` - What the account asks for.
/// * `sent` - What the request carries.
///
/// # Returns
///
/// `None` when `sent` is of a kind that can be checked.
fn factor_misfit(required: ResetFactor, sent: &ResetSecondFactor) -> Option<Response> {
    match (required, sent) {
        (ResetFactor::None, ResetSecondFactor::None)
        | (ResetFactor::Totp, ResetSecondFactor::Totp(_))
        | (ResetFactor::Passkey, ResetSecondFactor::Passkey { .. })
        | (ResetFactor::Totp | ResetFactor::Passkey, ResetSecondFactor::RecoveryCode(_)) => None,
        (ResetFactor::Totp, ResetSecondFactor::None | ResetSecondFactor::Passkey { .. }) => {
            Some(json_auth_error(
                StatusCode::UNAUTHORIZED,
                "second_factor_required",
                "Enter the code from your authenticator app.",
            ))
        }
        (ResetFactor::Passkey, ResetSecondFactor::None | ResetSecondFactor::Totp(_)) => {
            Some(json_auth_error(
                StatusCode::UNAUTHORIZED,
                "second_factor_required",
                "Confirm with one of your passkeys.",
            ))
        }
        (
            ResetFactor::None,
            ResetSecondFactor::Totp(_)
            | ResetSecondFactor::Passkey { .. }
            | ResetSecondFactor::RecoveryCode(_),
        ) => Some(json_auth_error(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "This account has no second factor; send none.",
        )),
    }
}

/// Finishes a reset: checks the account's second factor when it has one,
/// uses the link up, sets the password, signs every device out and mails
/// a password-changed notice to the verified address.
///
/// Access: anyone holding the link; a wrong second factor or a link that
/// does not work counts toward the client's sign-in throttle, and a wrong
/// authenticator code toward the account's own as well.
#[utoipa::path(
    post,
    path = "/api/auth/password-reset/finish",
    request_body = PasswordResetFinishBody,
    responses(
        (status = 200, description = "The password is set and every session signed out.", body = PasswordResetDone),
        (status = 400, description = "`bad_request` when the body is malformed, the password is blank, shorter than 8 characters or longer than 1024 bytes, or a second factor is sent for an account without one; `invalid_link` when the link is unknown, used, expired, for an address the account no longer has verified, or for a disabled account.", body = crate::http_error::ErrorJson, example = json!({"error": "invalid_link", "message": "This reset link is invalid or has expired. Ask for a new one.", "status": 400})),
        (status = 401, description = "The account's second factor is missing (`second_factor_required`) or wrong (`invalid_code`).", body = crate::http_error::ErrorJson, example = json!({"error": "second_factor_required", "message": "Enter the code from your authenticator app.", "status": 401})),
        (status = 415, description = "The body is not sent as `application/json`.", body = crate::http_error::ErrorJson),
        (status = 429, description = "Too many failed attempts from this client, or too many wrong codes for this account; retry after `Retry-After` seconds.", body = crate::auth::LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
        (status = 500, description = "The password could not be hashed, or the library could not be read or written.", body = crate::http_error::ErrorJson),
    ),
)]
#[doc(hidden)]
pub async fn post_password_reset_finish(
    State(state): State<Arc<AppState>>,
    ClientIp(client): ClientIp,
    headers: HeaderMap,
    body: Result<Json<PasswordResetFinish>, JsonRejection>,
) -> Response {
    let auth = state.auth_snapshot().await;
    let key = throttle_key(&client);
    if let Some(retry_after) = auth.login_throttle_check(&key).await {
        return too_many_requests(retry_after);
    }
    let finish = match body {
        Ok(Json(body)) => match body.validate() {
            Ok(finish) => finish,
            Err(bookclerk_library::LibraryError::Invalid(message)) => {
                return json_auth_error(StatusCode::BAD_REQUEST, "bad_request", message)
            }
            Err(_) => return invalid_link(),
        },
        Err(rejection) => return refused(&rejection),
    };
    let library = state.library_snapshot().await;
    let user = match link_user(&library, &finish.token).await {
        Ok(Some(user)) => user,
        Ok(None) => {
            let _ = auth.record_login_failure(&key).await;
            return invalid_link();
        }
        Err(_) => return unavailable(),
    };
    let required = match factor_for(&library, &user).await {
        Ok(required) => required,
        Err(_) => return unavailable(),
    };
    let wrong_factor = || {
        json_auth_error(
            StatusCode::UNAUTHORIZED,
            "invalid_code",
            "That second factor is not right. Try again.",
        )
    };
    if let Some(refusal) = factor_misfit(required, &finish.second_factor) {
        return refusal;
    }
    // An authenticator code counts for the account too, so changing address
    // does not buy more guesses. Counted before the password is hashed: a
    // locked account costs no hash.
    //
    // The password is hashed before the code is checked, so that nothing
    // that can wait stands between using the code up and what it is for.
    let mut hashed = None;
    // The time step of the authenticator code this reset used up.
    let mut code_step = None;
    if let ResetSecondFactor::Totp(code) = &finish.second_factor {
        let attempt = match auth
            .begin_account_attempt(&library, SignInAccount::User(user.id), CODE_STEP, &client)
            .await
        {
            Ok(attempt) => attempt,
            Err(AccountRefusal::Locked(retry_after)) => return too_many_requests(retry_after),
            Err(AccountRefusal::Unavailable) => return unavailable(),
        };
        let Ok(hash) = hash_new_password(&finish.password).await else {
            auth.withdraw_account_attempt(&library, &attempt).await;
            return unavailable();
        };
        hashed = Some(hash);
        match check_admitted_code(&auth, &library, &user, code, CODE_STEP, &attempt).await {
            Ok(Some(time_step)) => code_step = Some(time_step),
            Ok(None) => {
                let _ = auth.record_login_failure(&key).await;
                return wrong_factor();
            }
            Err(_) => return unavailable(),
        }
    }
    let mut stored = required.stored();
    match (required, &finish.second_factor) {
        // A code was checked above.
        (ResetFactor::None, ResetSecondFactor::None)
        | (ResetFactor::Totp, ResetSecondFactor::Totp(_)) => {}
        (ResetFactor::Totp | ResetFactor::Passkey, ResetSecondFactor::RecoveryCode(code)) => {
            let hash = match library.recovery_code_hash(user.id, code.selector()).await {
                Ok(hash) => hash,
                Err(_) => return unavailable(),
            };
            let matches = match hash {
                Some(hash) => match check_recovery_code(code, hash).await {
                    Ok(matches) => matches,
                    Err(_) => return unavailable(),
                },
                None => false,
            };
            if !matches {
                let _ = auth.record_login_failure(&key).await;
                return wrong_factor();
            }
            stored = bookclerk_library::notifications::PasswordResetFactor::RecoveryCode {
                selector: code.selector().to_string(),
            };
        }
        (
            ResetFactor::Passkey,
            ResetSecondFactor::Passkey {
                challenge_id,
                credential,
            },
        ) => {
            match crate::passkeys::finish_step_up(
                &state,
                &headers,
                user.id,
                RESET_PASSKEY_KIND,
                challenge_id,
                credential.credential(),
            )
            .await
            {
                Ok(_) => {}
                // A storage fault is not a wrong passkey: it spends no
                // attempt.
                Err(StatusCode::INTERNAL_SERVER_ERROR) => return unavailable(),
                Err(_) => {
                    let _ = auth.record_login_failure(&key).await;
                    return wrong_factor();
                }
            }
        }
        // Refused above.
        (ResetFactor::Totp, ResetSecondFactor::None | ResetSecondFactor::Passkey { .. })
        | (ResetFactor::Passkey, ResetSecondFactor::None | ResetSecondFactor::Totp(_))
        | (
            ResetFactor::None,
            ResetSecondFactor::Totp(_)
            | ResetSecondFactor::Passkey { .. }
            | ResetSecondFactor::RecoveryCode(_),
        ) => return wrong_factor(),
    }
    // The other factors are checked first: a wrong one costs no hash.
    let hash = match hashed {
        Some(hash) => hash,
        None => match hash_new_password(&finish.password).await {
            Ok(hash) => hash,
            Err(_) => return unavailable(),
        },
    };
    // Leaves the code usable for another try, once it is certain that the
    // password was not set with it.
    let release_code = || async {
        if let Some(time_step) = code_step {
            release_code_step(&library, user.id, time_step).await;
        }
    };
    // One atomic write sets the password, signs every session out and
    // spends the link, and repeats the factor check: a factor enrolled
    // since the check above, or a recovery code used meanwhile, makes it
    // refuse.
    let revoked = match library
        .redeem_password_reset(&finish.token, user.id, stored, &hash, Utc::now())
        .await
    {
        Ok(Some(done)) => done.revoked_sessions,
        Ok(None) => {
            release_code().await;
            let _ = auth.record_login_failure(&key).await;
            return invalid_link();
        }
        // The password may be set all the same, and the code used for it.
        Err(
            bookclerk_library::LibraryError::Unavailable(_)
            | bookclerk_library::LibraryError::OutcomeUnknown { .. },
        ) => return unavailable(),
        Err(_) => {
            release_code().await;
            return unavailable();
        }
    };
    auth.clear_recheck_lockout(user.id).await;
    if let Some(address) = user.email.as_deref() {
        crate::account_mail::queue_password_changed(&state, user.id, address).await;
    }
    Json(PasswordResetDone {
        ok: true,
        revoked_sessions: revoked,
    })
    .into_response()
}

/// Starts a recovery for an account whose second factor and recovery
/// codes are lost: uses the link up and keeps the new password until the
/// recovery completes, when an administrator approves it or, unless the
/// library turned it off for the account's role, once its wait is over.
/// Nothing about the account changes until then. A notice with a link
/// that cancels it goes to the verified address now and daily, and
/// signing in to the web app also cancels it (a clerk app's library-card
/// sign-in does not). Other Owners hear when an Administrator or Owner
/// starts one.
///
/// Access: anyone holding the link; a link that does not work counts
/// toward the client's sign-in throttle.
#[utoipa::path(
    post,
    path = "/api/auth/password-reset/recovery",
    request_body = PasswordResetRecoveryBody,
    responses(
        (status = 202, description = "The recovery started.", body = PasswordResetRecoveryStarted),
        (status = 400, description = "`bad_request` when the body is malformed, the password is blank, shorter than 8 characters or longer than 1024 bytes, or the account has no second factor to recover (finish the reset instead); `invalid_link` when the link is unknown, used, expired, for an address the account no longer has verified, or for a disabled account.", body = crate::http_error::ErrorJson, example = json!({"error": "invalid_link", "message": "This reset link is invalid or has expired. Ask for a new one.", "status": 400})),
        (status = 415, description = "The body is not sent as `application/json`.", body = crate::http_error::ErrorJson),
        (status = 429, description = "Too many failed attempts from this client; retry after `Retry-After` seconds.", body = crate::auth::LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
        (status = 500, description = "The password could not be hashed, or the library could not be read or written.", body = crate::http_error::ErrorJson),
    ),
)]
#[doc(hidden)]
pub async fn post_password_reset_recovery(
    State(state): State<Arc<AppState>>,
    ClientIp(client): ClientIp,
    body: Result<Json<PasswordResetRecovery>, JsonRejection>,
) -> Response {
    let auth = state.auth_snapshot().await;
    let key = throttle_key(&client);
    if let Some(retry_after) = auth.login_throttle_check(&key).await {
        return too_many_requests(retry_after);
    }
    let recovery = match body {
        Ok(Json(body)) => match body.validate() {
            Ok(recovery) => recovery,
            Err(bookclerk_library::LibraryError::Invalid(message)) => {
                return json_auth_error(StatusCode::BAD_REQUEST, "bad_request", message)
            }
            Err(_) => return invalid_link(),
        },
        Err(rejection) => return refused(&rejection),
    };
    // Hold off a database swap from the snapshot through the notices, so
    // the recovery and the mail it sends land on one store.
    let Ok(_permit) = crate::jobs::admission_permit(&state).await else {
        return unavailable();
    };
    let library = state.library_snapshot().await;
    let user = match link_user(&library, &recovery.token).await {
        Ok(Some(user)) => user,
        Ok(None) => {
            let _ = auth.record_login_failure(&key).await;
            return invalid_link();
        }
        Err(_) => return unavailable(),
    };
    match factor_for(&library, &user).await {
        Ok(ResetFactor::Totp | ResetFactor::Passkey) => {}
        Ok(ResetFactor::None) => {
            return json_auth_error(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "This account has no second factor to recover; finish the reset instead.",
            )
        }
        Err(_) => return unavailable(),
    }
    let policy = match library.recovery_policy().await {
        Ok(policy) => policy,
        Err(_) => return unavailable(),
    };
    let Ok(hash) = hash_new_password(&recovery.password).await else {
        return unavailable();
    };
    let now = Utc::now();
    let completes_at = policy.delay_for(user.role).map(|delay| now + delay);
    match library
        .start_recovery(
            &recovery.token,
            user.id,
            user.role,
            &hash,
            completes_at,
            now,
        )
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            let _ = auth.record_login_failure(&key).await;
            return invalid_link();
        }
        Err(_) => return unavailable(),
    }
    match library.recovery_request(user.id).await {
        Ok(Some(request)) => {
            crate::recovery::send_notices(&state, &library, &request).await;
            crate::recovery::alert_owners(&state, &library, &request).await;
        }
        Ok(None) => {}
        Err(err) => {
            tracing::warn!(user_id = user.id, error = %err, "could not read a new recovery")
        }
    }
    (
        StatusCode::ACCEPTED,
        Json(PasswordResetRecoveryStarted {
            ok: true,
            completes_at,
        }),
    )
        .into_response()
}
