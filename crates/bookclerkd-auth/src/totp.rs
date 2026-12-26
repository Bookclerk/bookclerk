//! TOTP authenticator-app MFA for local password login.
//!
//! Secrets are sealed in `encrypted_secrets` (`kind=totp`, `account_type=user`).
//! Passkey sign-in is a separate second factor and does not require TOTP.

use crate::openapi::{Access, RouteGroup};
use std::sync::Arc;
use utoipa_axum::{router::OpenApiRouter, routes};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_library::{
    build_sealed_record, get_secret, secret_account_type, secret_kind, unseal_secret,
    upsert_secret, LibraryStore,
};
use chrono::{Duration as ChronoDuration, Utc};
use qrcode::render::svg;
use qrcode::QrCode;
use serde::{Deserialize, Serialize};
use totp_rs::{Algorithm, Builder, Secret, Totp};
use uuid::Uuid;

use crate::api::AppState;
use crate::auth::{
    issue_portal_session, require_portal_identity, require_recent_portal_reauth, too_many_requests,
    CallerRefusal, ClientIp, OperatorAuthState,
};
use bookclerkd_core::account_throttle::{
    release_code_step, AccountAttempt, AccountRefusal, SignInAccount, SignInStep,
};

/// Pending enroll secret name (replaced on confirm).
#[doc(hidden)]
pub const TOTP_PENDING: &str = "pending";
/// Confirmed authenticator secret name.
pub const TOTP_PRIMARY: &str = "primary";
/// WebAuthn-challenge kind used between password login and TOTP verify.
const TOTP_LOGIN_KIND: &str = "totp_login";

/// TOTP HTTP routes: login is public, enrollment resolves the caller's
/// session in its handlers, and the MFA policy needs the operator or an
/// Owner.
///
/// # Returns
///
/// The login and enrollment group, then the policy group.
// Out of line so it is optimized apart from `api::route_groups`.
#[inline(never)]
#[doc(hidden)]
pub fn route_groups() -> Vec<RouteGroup> {
    let public = OpenApiRouter::new()
        .routes(routes!(login_verify))
        .routes(routes!(enroll_begin))
        .routes(routes!(enroll_finish))
        .routes(routes!(disable_totp, totp_status));
    // An Owner may read the policy; changing it needs the operator (or an
    // elevated Owner), since turning it off weakens every account's sign-in.
    let policy = OpenApiRouter::new().routes(routes!(get_mfa_policy));
    let policy_write = OpenApiRouter::new().routes(routes!(put_mfa_policy));
    vec![
        RouteGroup::new(public, Access::Public),
        RouteGroup::new(policy, Access::OperatorOrOwner),
        RouteGroup::new(policy_write, Access::Operator),
    ]
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body for `GET /api/auth/totp`.
pub struct TotpStatus {
    /// Whether an authenticator app is confirmed for the caller.
    #[schema(example = true)]
    pub enabled: bool,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body after TOTP enrollment began: what the authenticator app needs.
pub struct TotpEnrollment {
    /// Pending base32 secret, for typing into an app by hand.
    #[schema(example = "JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP")]
    pub secret: String,
    /// `otpauth://` URL the QR code encodes.
    #[schema(
        example = "otpauth://totp/Bookclerk:sam?secret=JBSWY3DPEHPK3PXPJBSWY3DPEHPK3PXP&issuer=Bookclerk&algorithm=SHA1&digits=6&period=30"
    )]
    pub otpauth_url: String,
    /// The QR code as an SVG document, ready to inline.
    #[schema(example = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 37 37\">…</svg>")]
    pub qr_svg: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// The answer to a confirmed TOTP enrollment.
pub struct TotpEnrolled {
    /// Always `true`.
    #[schema(example = true)]
    pub ok: bool,
    /// Ten single-use recovery codes, when this is the caller's first
    /// second factor; shown this once. Absent when the caller already had
    /// codes.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = json!(["7K3M-Q9TB-2XWD-HF6P", "M4RE-8N2V-TQ7K-ZC3J"]))]
    pub recovery_codes: Option<Vec<String>>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// The host-wide second-factor policy.
pub struct MfaPolicy {
    /// Whether every password sign-in must be followed by a passkey or authenticator code.
    #[schema(example = false)]
    pub require_second_factor: bool,
}

/// Failed TOTP login (wrong code, expired challenge, or missing secret).
#[doc(hidden)]
pub fn invalid_authenticator_code() -> Response {
    crate::auth::json_auth_error(
        StatusCode::UNAUTHORIZED,
        "invalid_code",
        "Invalid authenticator code.",
    )
}

/// Account id string used as `encrypted_secrets.account_id` for a user TOTP row.
///
/// # Arguments
///
/// * `user_id` - First-party user id.
#[doc(hidden)]
pub fn totp_account_id(user_id: i64) -> String {
    user_id.to_string()
}

/// Builds a SHA1 / 6-digit / 30s TOTP from a base32 secret.
///
/// # Errors
///
/// Returns 500 when the secret cannot be decoded or the TOTP constructor fails.
#[doc(hidden)]
pub fn totp_from_secret(secret_b32: &str, account: &str) -> Result<Totp, StatusCode> {
    let secret = Secret::try_from_base32(secret_b32.trim())
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Builder::new()
        .with_algorithm(Algorithm::SHA1)
        .with_digits(6)
        .with_skew(1)
        .with_step_duration(30)
        .with_secret(secret)
        .with_issuer(Some("Bookclerk"))
        .with_account_name(account)
        .build()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

/// Account name shown in authenticator apps (login, email, or a stable fallback).
///
/// # Arguments
///
/// * `user` - First-party user whose login, email, or display name is used.
#[doc(hidden)]
pub fn totp_account_label(user: &bookclerk_library::UserRecord) -> String {
    user.login_name
        .as_deref()
        .or(user.email.as_deref())
        .or(user.display_name.as_deref())
        .unwrap_or("bookclerk-user")
        .to_string()
}

/// Loads and unseals a TOTP secret row (`pending` or `primary`).
///
/// # Errors
///
/// Returns 500 when the store or unseal fails.
#[doc(hidden)]
pub async fn load_totp_secret(
    library: &LibraryStore,
    user_id: i64,
    name: &str,
) -> Result<Option<String>, StatusCode> {
    let row = get_secret(
        library.db(),
        secret_kind::TOTP,
        Some("local"),
        secret_account_type::USER,
        Some(&totp_account_id(user_id)),
        name,
    )
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let bytes = unseal_secret(&row).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

/// Seals and upserts a TOTP secret row for `user_id`.
///
/// # Errors
///
/// Returns 500 when seal or upsert fails.
#[doc(hidden)]
pub async fn store_totp_secret(
    library: &LibraryStore,
    user_id: i64,
    name: &str,
    secret_b32: &str,
) -> Result<(), StatusCode> {
    let record = build_sealed_record(
        secret_b32.as_bytes(),
        secret_kind::TOTP,
        "local",
        secret_account_type::USER,
        &totp_account_id(user_id),
        name,
    )
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    upsert_secret(library.db(), &record)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

/// Renders `otpauth://` as a compact SVG QR code.
///
/// # Arguments
///
/// * `otpauth` - Authenticator-app URL from [`Totp::to_url`].
///
/// # Errors
///
/// Returns 500 when QR encoding fails.
#[doc(hidden)]
pub fn qr_svg(otpauth: &str) -> Result<String, StatusCode> {
    let code = QrCode::new(otpauth.as_bytes()).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(code
        .render()
        .min_dimensions(160, 160)
        .dark_color(svg::Color("#0b3553"))
        .light_color(svg::Color("#fbf7ee"))
        .build())
}

/// Resolves the signed-in user from the portal session.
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
    let user_id = identity.user_id.ok_or(StatusCode::UNAUTHORIZED)?;
    Ok(library
        .get_user(user_id)
        .await
        .map_err(|_| CallerRefusal::SessionCheckUnavailable)?
        .ok_or(StatusCode::UNAUTHORIZED)?)
}

pub use bookclerkd_core::second_factor::{
    enrollment_blocks, enrollment_exempt, require_second_factor,
};

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// Password accepted, but an authenticator-app code is needed before a session is issued.
pub struct TotpChallenge {
    /// Always `true`: the password step succeeded.
    #[schema(example = true)]
    pub ok: bool,
    /// The second step the client must complete.
    pub mfa: TotpChallengeDetails,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// The pending second-factor step after a password login.
pub struct TotpChallengeDetails {
    /// Always `totp`: finish with `POST /api/auth/totp/login`.
    #[schema(example = "totp")]
    pub method: &'static str,
    /// Challenge to send with the code; expires after five minutes.
    #[schema(example = "2c7e4f0a-9b1d-4e3c-a5f6-7d8e9f0a1b2c")]
    pub challenge_id: String,
}

/// After a successful password check: TOTP challenge, passkey-required 403, or `None` to issue a session.
///
/// # Errors
///
/// Returns 403 when policy requires a passkey (user has passkeys but no TOTP), or 500 on store errors.
pub(crate) async fn after_password_verified(
    library: &LibraryStore,
    user: &bookclerk_library::UserRecord,
    require_second_factor: bool,
) -> Result<Option<Response>, StatusCode> {
    if user.totp_enabled {
        let challenge_id = Uuid::new_v4().to_string();
        library
            .insert_webauthn_challenge(
                &challenge_id,
                Some(user.id),
                TOTP_LOGIN_KIND,
                "{}",
                Utc::now() + ChronoDuration::minutes(5),
            )
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        return Ok(Some(
            Json(TotpChallenge {
                ok: true,
                mfa: TotpChallengeDetails {
                    method: "totp",
                    challenge_id,
                },
            })
            .into_response(),
        ));
    }
    if require_second_factor {
        let passkeys = library
            .count_webauthn_credentials(user.id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if passkeys > 0 {
            return Ok(Some(crate::auth::json_auth_error(
                StatusCode::FORBIDDEN,
                "passkey_required",
                "This server requires a passkey or authenticator app. Sign in with a passkey.",
            )));
        }
    }
    Ok(None)
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// Optional current password for enroll/disable step-up.
#[schema(as = TotpReauthBody)]
#[doc(hidden)]
pub struct ReauthBody {
    #[serde(default)]
    /// Password used for recent-reauth when the user already has a credential.
    #[schema(example = "correct horse battery staple")]
    pub current_password: Option<String>,
}

/// GET `/api/auth/totp` — whether TOTP is confirmed for this user.
#[utoipa::path(
    get,
    path = "/api/auth/totp",
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "Whether TOTP is on for the caller.", body = TotpStatus),
        (status = 401, description = "The caller is not signed in."),
        (status = 500, description = "The user could not be read."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn totp_status(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<TotpStatus>, CallerRefusal> {
    let user = require_user(&state, &headers).await?;
    Ok(Json(TotpStatus {
        enabled: user.totp_enabled,
    }))
}

/// Starts TOTP enrollment: new pending secret, otpauth URL, and QR SVG.
#[utoipa::path(
    post,
    path = "/api/auth/totp/enroll/begin",
    request_body = ReauthBody,
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "A pending secret, its otpauth URL and a QR code SVG.", body = TotpEnrollment),
        (status = 401, description = "The caller is not signed in, or the session is older than fifteen minutes and `current_password` is missing or wrong."),
        (status = 429, description = "Too many wrong `current_password` attempts for this account; try again after the lockout."),
        (status = 409, description = "TOTP is already on."),
        (status = 500, description = "The secret could not be sealed and stored, or the library could not be read."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn enroll_begin(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<ReauthBody>,
) -> Result<Json<TotpEnrollment>, CallerRefusal> {
    let user = require_user(&state, &headers).await?;
    if user.totp_enabled {
        return Err(StatusCode::CONFLICT.into());
    }
    require_recent_portal_reauth(&state, &headers, user.id, body.current_password.as_deref())
        .await?;
    let library = state.library_snapshot().await;
    let secret = Secret::generate();
    let encoded = secret.to_base32();
    let account = totp_account_label(&user);
    let totp = totp_from_secret(&encoded, &account)?;
    let otpauth_url = totp
        .to_url()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    store_totp_secret(&library, user.id, TOTP_PENDING, &encoded).await?;
    let qr_svg = qr_svg(&otpauth_url)?;
    Ok(Json(TotpEnrollment {
        secret: encoded,
        otpauth_url,
        qr_svg,
    }))
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// First TOTP code that confirms the pending secret.
#[doc(hidden)]
pub struct EnrollFinish {
    /// Six-digit code from the authenticator app.
    #[schema(example = "492817")]
    pub code: String,
}

/// Confirms the pending secret with a valid code and sets `users.totp_enabled`.
#[utoipa::path(
    post,
    path = "/api/auth/totp/enroll/finish",
    request_body = EnrollFinish,
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "TOTP is on; the first second factor also brings recovery codes.", body = TotpEnrolled),
        (status = 400, description = "No enrollment is pending; start one first."),
        (status = 401, description = "The caller is not signed in (the standard error body), or the code is wrong (`invalid_code`).", body = crate::http_error::ErrorJson, examples(
            ("invalid_code" = (summary = "The code is wrong.", value = json!({"error": "invalid_code", "message": "Invalid authenticator code.", "status": 401}))),
            ("not_signed_in" = (summary = "The caller is not signed in.", value = json!({"error": "unauthorized", "message": "Sign in to use this, or check the credentials you sent.", "status": 401}))),
        )),
        (status = 409, description = "TOTP is already on."),
        (status = 500, description = "The pending secret could not be read, or the enrollment could not be confirmed."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn enroll_finish(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<EnrollFinish>,
) -> Result<Response, CallerRefusal> {
    let user = require_user(&state, &headers).await?;
    if user.totp_enabled {
        return Err(StatusCode::CONFLICT.into());
    }
    let library = state.library_snapshot().await;
    let Some(secret) = load_totp_secret(&library, user.id, TOTP_PENDING).await? else {
        return Err(StatusCode::BAD_REQUEST.into());
    };
    let account = totp_account_label(&user);
    let totp = totp_from_secret(&secret, &account)?;
    let code = body.code.trim();
    if totp.check_current(code).is_none() {
        return Ok(crate::auth::json_auth_error(
            StatusCode::UNAUTHORIZED,
            "invalid_code",
            "Invalid authenticator code.",
        ));
    }
    library
        .confirm_totp_enrollment(user.id, &secret)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let _ = library
        .insert_security_audit_event(&format!("user:{}", user.id), "totp_enroll", None)
        .await;
    let recovery_codes = crate::recovery_codes::issue_first_set(&library, user.id).await;
    Ok(Json(TotpEnrolled {
        ok: true,
        recovery_codes,
    })
    .into_response())
}

/// Disables TOTP after recent reauth and deletes sealed secrets; the
/// recovery codes go too when no passkey remains.
#[utoipa::path(
    delete,
    path = "/api/auth/totp",
    request_body = ReauthBody,
    security(("portalSession" = [])),
    responses(
        (status = 200, description = "TOTP is off.", body = crate::auth::OkResponse),
        (status = 401, description = "The caller is not signed in, or the session is older than fifteen minutes and `current_password` is missing or wrong."),
        (status = 429, description = "Too many wrong `current_password` attempts for this account; try again after the lockout."),
        (status = 500, description = "The library could not be read or written."),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn disable_totp(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<ReauthBody>,
) -> Result<Json<crate::auth::OkResponse>, CallerRefusal> {
    let user = require_user(&state, &headers).await?;
    require_recent_portal_reauth(&state, &headers, user.id, body.current_password.as_deref())
        .await?;
    let library = state.library_snapshot().await;
    library
        .disable_user_totp(user.id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let _ = library
        .insert_security_audit_event(&format!("user:{}", user.id), "totp_disable", None)
        .await;
    Ok(Json(crate::auth::OkResponse::OK))
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// TOTP code plus the challenge id from password login.
#[doc(hidden)]
pub struct LoginVerify {
    /// Server-issued challenge id (5-minute TTL, single use).
    #[schema(example = "2c7e4f0a-9b1d-4e3c-a5f6-7d8e9f0a1b2c")]
    pub challenge_id: String,
    /// Six-digit authenticator code.
    #[schema(example = "492817")]
    pub code: String,
}

/// Completes password+TOTP login and issues a portal session cookie.
#[utoipa::path(
    post,
    path = "/api/auth/totp/login",
    request_body = LoginVerify,
    responses(
        (status = 200, description = "Signed in; the response sets the portal session cookie.", body = crate::auth::PortalSessionIssued),
        (status = 401, description = "The challenge is unknown or expired, TOTP is off for the user, or the code is wrong (`invalid_code`); or the challenged user no longer exists (the standard error body).", body = crate::http_error::ErrorJson, examples(
            ("invalid_code" = (summary = "The challenge or code is not accepted.", value = json!({"error": "invalid_code", "message": "Invalid authenticator code.", "status": 401}))),
            ("user_gone" = (summary = "The challenged user no longer exists.", value = json!({"error": "unauthorized", "message": "Sign in to use this, or check the credentials you sent.", "status": 401}))),
        )),
        (status = 429, description = "Too many failed attempts from this client or for this account; retry after `Retry-After` seconds.", body = crate::auth::LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
        (status = 500, description = "The user or secret could not be read, or the session could not be stored."),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn login_verify(
    State(state): State<Arc<AppState>>,
    ClientIp(client_key): ClientIp,
    headers: HeaderMap,
    Json(body): Json<LoginVerify>,
) -> Result<Response, StatusCode> {
    let auth = state.auth_snapshot().await;
    let attempt = match auth.begin_login_attempt(&client_key).await {
        Ok(attempt) => attempt,
        Err(retry_after) => {
            return Ok(too_many_requests(retry_after));
        }
    };
    let library = state.library_snapshot().await;
    match login_verify_counted(&state, &auth, &library, &client_key, &headers, &body).await {
        Ok((res, false)) => Ok(res),
        Ok((res, true)) => {
            auth.withdraw_login_attempt(&attempt).await;
            Ok(res)
        }
        // A fault is not a wrong code.
        Err(status) => {
            if status.is_server_error() {
                auth.withdraw_login_attempt(&attempt).await;
            }
            Err(status)
        }
    }
}

/// [`login_verify`] once the attempt is counted for the client; answers the
/// response and whether the user is signed in.
///
/// Each guess needs a challenge of its own, which a right password gives
/// out, so guesses are held back by the account's own count, which a right
/// password does not clear.
///
/// # Errors
///
/// Returns 401 when the challenged user is gone, and 500 when the library or
/// the secret cannot be read or the session cannot be stored; neither counts
/// for the account.
async fn login_verify_counted(
    state: &AppState,
    auth: &OperatorAuthState,
    library: &LibraryStore,
    client_key: &str,
    headers: &HeaderMap,
    body: &LoginVerify,
) -> Result<(Response, bool), StatusCode> {
    let Some((Some(uid), _)) = library
        .take_webauthn_challenge(
            &body.challenge_id,
            TOTP_LOGIN_KIND,
            &bookclerk_library::ConsumeCallId::new(),
        )
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    else {
        return Ok((invalid_authenticator_code(), false));
    };
    let user = library
        .get_user(uid)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let account = SignInAccount::User(uid);
    let time_step = match check_code_counted(
        auth,
        library,
        &user,
        &body.code,
        SignInStep::SecondFactor,
        client_key,
    )
    .await?
    {
        CodeCheck::Right(time_step) => time_step,
        CodeCheck::Wrong => return Ok((invalid_authenticator_code(), false)),
        CodeCheck::Locked(retry_after) => return Ok((too_many_requests(retry_after), false)),
    };
    let res = match issue_portal_session(state, library, &user, headers, "totp_login").await {
        Ok(res) => res,
        Err(status) => {
            release_code_step(library, uid, time_step).await;
            return Err(status);
        }
    };
    auth.remember_sign_in_client(library, account, client_key)
        .await;
    Ok((res, true))
}

/// How a counted authenticator code check ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodeCheck {
    /// The code was right and is now used up; the account's count for the
    /// step was cleared. Carries the code's time step, to release it
    /// ([`release_code_step`]) if what it was for fails.
    Right(u64),
    /// The code was wrong or already used, or the user has no authenticator;
    /// the miss was counted.
    Wrong,
    /// The account is locked for this long; the code was not checked.
    Locked(std::time::Duration),
}

/// Checks `code` for `user` under the account's count for `step`, and
/// accepts each code only once.
///
/// # Arguments
///
/// * `auth` - Operator auth state holding the counts.
/// * `library` - The library holding the sealed secret.
/// * `user` - The user whose code it is.
/// * `code` - The code as typed.
/// * `step` - The step of signing in the code is for.
/// * `client` - The client's throttle key.
///
/// # Errors
///
/// Returns 500 when the attempt cannot be counted, or the secret cannot be
/// read or decoded; that does not count as a miss.
pub(crate) async fn check_code_counted(
    auth: &OperatorAuthState,
    library: &LibraryStore,
    user: &bookclerk_library::UserRecord,
    code: &str,
    step: SignInStep,
    client: &str,
) -> Result<CodeCheck, StatusCode> {
    let account = SignInAccount::User(user.id);
    let attempt = match auth
        .begin_account_attempt(library, account, step, client)
        .await
    {
        Ok(attempt) => attempt,
        Err(AccountRefusal::Locked(retry_after)) => return Ok(CodeCheck::Locked(retry_after)),
        Err(AccountRefusal::Unavailable) => return Err(StatusCode::INTERNAL_SERVER_ERROR),
    };
    let time_step = check_admitted_code(auth, library, user, code, step, &attempt).await?;
    Ok(time_step.map_or(CodeCheck::Wrong, CodeCheck::Right))
}

/// [`check_code_counted`] for an attempt the account's count already
/// admitted, for a caller with work to do between the two. Settles the
/// attempt.
///
/// # Arguments
///
/// * `auth` - Operator auth state holding the counts.
/// * `library` - The library holding the sealed secret.
/// * `user` - The user whose code it is.
/// * `code` - The code as typed.
/// * `step` - The step `attempt` was counted for.
/// * `attempt` - The counted attempt, of `user`.
///
/// # Returns
///
/// The time step of a right code, which is now used up; `None` for a miss.
///
/// # Errors
///
/// Returns 500 when the secret cannot be read or decoded, or the library
/// cannot tell whether the code was used before; the attempt is withdrawn
/// then.
pub(crate) async fn check_admitted_code(
    auth: &OperatorAuthState,
    library: &LibraryStore,
    user: &bookclerk_library::UserRecord,
    code: &str,
    step: SignInStep,
    attempt: &AccountAttempt,
) -> Result<Option<u64>, StatusCode> {
    let time_step = match verify_user_totp(library, user, code).await {
        Ok(time_step) => time_step,
        Err(status) => {
            auth.withdraw_account_attempt(library, attempt).await;
            return Err(status);
        }
    };
    if let Some(time_step) = time_step {
        match library.use_sign_in_code_step(user.id, time_step).await {
            Ok(true) => {
                auth.account_attempt_succeeded(library, attempt).await;
                return Ok(Some(time_step));
            }
            // Someone used it before.
            Ok(false) => {}
            Err(err) => {
                tracing::warn!(error = %err, "an authenticator code could not be used up");
                auth.withdraw_account_attempt(library, attempt).await;
                return Err(StatusCode::INTERNAL_SERVER_ERROR);
            }
        }
    }
    let account = SignInAccount::User(user.id);
    crate::auth::audit_account_lockout(library, account, step, attempt).await;
    Ok(None)
}

/// Checks `code` against `user`'s confirmed authenticator secret: the
/// step-up a shared branch join asks for on the consent page. Answers the
/// code's time step, or `None` when the user has no confirmed TOTP or the
/// code is wrong.
///
/// # Errors
///
/// Returns 500 when the secret cannot be read or decoded.
#[doc(hidden)]
pub async fn verify_user_totp(
    library: &LibraryStore,
    user: &bookclerk_library::UserRecord,
    code: &str,
) -> Result<Option<u64>, StatusCode> {
    if !user.totp_enabled {
        return Ok(None);
    }
    let Some(secret) = load_totp_secret(library, user.id, TOTP_PRIMARY).await? else {
        return Ok(None);
    };
    let secret = zeroize::Zeroizing::new(secret);
    let totp = totp_from_secret(&secret, &totp_account_label(user))?;
    Ok(totp.check_current(code.trim()))
}

/// A current code for `secret_b32` (tests that step up with TOTP).
///
/// # Panics
///
/// Panics when a fixture step fails; only test setup calls it.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub fn current_test_code(secret_b32: &str) -> String {
    totp_from_secret(secret_b32, "test")
        .expect("totp")
        .generate_current()
        .to_string()
}

/// Current MFA policy (`require_second_factor`).
#[utoipa::path(
    get,
    path = "/api/auth/mfa-policy",
    responses(
        (status = 200, description = "Whether a second factor is required.", body = MfaPolicy),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller is neither the operator nor an Owner (`forbidden`), or must enroll a second factor first (`mfa_enrollment_required`).", body = crate::http_error::ErrorJson, examples(
            ("forbidden" = (summary = "The caller is neither the operator nor an Owner.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
            ("mfa_enrollment_required" = (summary = "The Owner must enroll a second factor first.", value = json!({"error": "mfa_enrollment_required", "message": "This server requires a passkey or authenticator app. Set one up to continue, or log out and finish later.", "status": 403}))),
        )),
    ),
)]
#[doc(hidden)]
pub async fn get_mfa_policy(State(state): State<Arc<AppState>>) -> Json<MfaPolicy> {
    let require_second_factor = require_second_factor(&state).await;
    Json(MfaPolicy {
        require_second_factor,
    })
}

#[derive(Debug, Deserialize, utoipa::ToSchema)]
/// PUT body for the host-wide second-factor policy.
#[doc(hidden)]
pub struct MfaPolicyPut {
    /// When true, password login requires TOTP or the user must use a passkey.
    #[schema(example = true)]
    pub require_second_factor: bool,
}

/// Persists `daemon.auth.require_second_factor` to `config.toml`.
#[utoipa::path(
    put,
    path = "/api/auth/mfa-policy",
    request_body = MfaPolicyPut,
    responses(
        (status = 200, description = "The policy after the change.", body = MfaPolicy),
        (status = 500, description = "The configuration path is unknown or the configuration file could not be written (`internal_error`).", body = crate::http_error::ErrorJson, example = json!({"error": "internal_error", "message": "failed to write config.toml: Permission denied (os error 13)", "status": 500})),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn put_mfa_policy(
    State(state): State<Arc<AppState>>,
    Json(body): Json<MfaPolicyPut>,
) -> Result<Json<MfaPolicy>, Response> {
    let _reload_guard = state.reload_lock.lock().await;
    let config_path = {
        let cfg = state.config.read().await;
        cfg.paths.as_ref().map(|p| p.config_file.clone())
    };
    let Some(config_path) = config_path else {
        return Err(crate::auth::json_auth_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "config path is not available",
        ));
    };
    {
        let mut staged = state.config.read().await.clone();
        staged.daemon.auth.require_second_factor = body.require_second_factor;
        staged.write_toml_file(&config_path).map_err(|err| {
            crate::auth::json_auth_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                format!("failed to write config.toml: {err}"),
            )
        })?;
    }
    {
        let mut cfg = state.config.write().await;
        cfg.daemon.auth.require_second_factor = body.require_second_factor;
    }
    Ok(Json(MfaPolicy {
        require_second_factor: body.require_second_factor,
    }))
}
