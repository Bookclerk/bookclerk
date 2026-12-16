//! Recovery without a second factor (`docs/adr/notifications.md` decision
//! 8, `docs/server/sign-in.md#recovery-without-a-second-factor`).
//!
//! A patron who lost their authenticator, passkeys and recovery codes
//! starts a recovery from a password-reset link
//! (`POST /api/auth/password-reset/recovery`, in `password_reset`). It
//! completes when an administrator approves it here, or once the delay
//! the library's policy sets for the patron's role is over; the
//! notification sweep completes due recoveries and mails a notice with a
//! cancel link when one starts and daily after. Opening a cancel link,
//! signing in to the web app (not a clerk app's library card), resetting
//! with a second factor or an administrator's
//! refusal cancels it. Other Owners hear when an Administrator or Owner
//! starts one.

use std::sync::Arc;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_library::control_plane::AdminControl;
use bookclerk_library::notifications::{
    AccountMailKind, RecoveryCancelLink, RecoveryPolicy, RecoveryPolicyRequest, RecoveryRequest,
    MAX_RECOVERY_DELAY_DAYS,
};
use bookclerk_library::{
    CompletedRecovery, LibraryStore, OwedRecoveryNotice, RecoveryCompletion, RecoveryRefusal,
    UserRecord, UserRole,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tracing::warn;
use utoipa_axum::{router::OpenApiRouter, routes};

use crate::api::AppState;
use crate::auth::{
    authorize_provisioner, json_auth_error, password_throttle_key, require_admin_control,
    too_many_requests, CallerRefusal, ClientIp,
};
use crate::openapi::{Access, RouteGroup};

/// Most pending recoveries one page of the administrators' list holds.
#[doc(hidden)]
pub const MAX_RECOVERY_PAGE: u64 = 100;

/// The recovery routes: the cancel link and the administrators' queue
/// (public; the link is the proof, and the queue checks its caller), then
/// the policy (the operator or an Owner).
///
/// # Returns
///
/// The two groups.
#[inline(never)]
#[doc(hidden)]
pub fn route_groups() -> Vec<RouteGroup> {
    let public = OpenApiRouter::new()
        .routes(routes!(post_recovery_cancel))
        .routes(routes!(get_recoveries))
        .routes(routes!(post_recovery_approve))
        .routes(routes!(delete_recovery));
    let owner = OpenApiRouter::new().routes(routes!(get_recovery_policy, put_recovery_policy));
    vec![
        RouteGroup::new(public, Access::Public),
        RouteGroup::new(owner, Access::OperatorOrOwner),
    ]
}

/// The library's delayed self-recovery policy.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecoveryPolicyJson {
    /// Days a Member's recovery waits before it completes on its own, 0
    /// to 90; 0 turns delayed recovery off for Members, so only an
    /// administrator's approval completes theirs.
    #[schema(example = 3, maximum = 90)]
    member_delay_days: u32,
    /// Days an Administrator's or Owner's recovery waits, 0 to 90; 0
    /// turns it off for them.
    #[schema(example = 7, maximum = 90)]
    administrator_delay_days: u32,
}

impl From<RecoveryPolicy> for RecoveryPolicyJson {
    fn from(policy: RecoveryPolicy) -> Self {
        Self {
            member_delay_days: policy.member_delay_days,
            administrator_delay_days: policy.administrator_delay_days,
        }
    }
}

/// The answer to a cancel link, the same whether or not it cancelled
/// anything.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct RecoveryCancelDone {
    /// Always true.
    #[schema(example = true)]
    ok: bool,
}

/// The body of `POST /api/auth/recovery/cancel`.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)] // Documents the body; the route reads `RecoveryCancelLink`.
pub(crate) struct RecoveryCancelBody {
    /// The token from the notice's link: 64 lowercase hex characters.
    #[schema(
        example = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08",
        pattern = "^[0-9a-f]{64}$",
        min_length = 64,
        max_length = 64
    )]
    token: String,
}

/// One pending recovery in the administrators' list.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct PendingRecovery {
    /// The user recovering (`users.id`).
    #[schema(example = 7)]
    user_id: i64,
    /// Their display name, when they have one.
    #[schema(example = "Dana")]
    display_name: Option<String>,
    /// Their role: `owner`, `administrator` or `member`.
    #[schema(example = "member")]
    role: String,
    /// The verified address the reset link went to.
    #[schema(example = "dana@example.com")]
    email: String,
    /// When it started; approving or refusing passes it back, so a
    /// recovery started again since is not acted on unseen.
    #[schema(example = "2026-11-26T09:30:00Z")]
    started_at: DateTime<Utc>,
    /// When it becomes due to complete on its own. From then on a sweep
    /// (they run every minute, up to 100 due recoveries each) may
    /// complete it, while the account is enabled and still has the
    /// verified address the recovery started from; it may stay pending
    /// after this time. `null` while only an approval completes it,
    /// including while the account's current role differs from the role
    /// the recovery started as, whose wait this is; should the account
    /// return to that role, the wait applies again.
    #[schema(example = "2026-11-29T09:30:00Z")]
    completes_at: Option<DateTime<Utc>>,
    /// Whether the caller may approve or refuse it: the provisioning rules
    /// allow them to act on this account (an Administrator only on a
    /// Member, and only with member management on; an Owner's recovery
    /// needs the operator or an elevated Owner), and it is not their own.
    #[schema(example = true)]
    actionable: bool,
}

/// One page of pending recoveries.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct PendingRecoveryPage {
    /// The page, by user id.
    recoveries: Vec<PendingRecovery>,
    /// The `after` to pass for the next page: the last user id this page
    /// scanned, which may not be the last one listed, since a recovery
    /// whose account could not be read is skipped. `null` when the scan
    /// found nothing more. Keep asking until it is `null`: a page may be
    /// empty with a cursor, and a page shorter than `limit` does not mean
    /// the list ended, since the database may cap a page.
    #[schema(required = true, example = 7)]
    next_after: Option<i64>,
}

/// The query of `GET /api/users/recoveries`.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[doc(hidden)]
pub struct RecoveryPageQuery {
    /// The `next_after` of the previous page; omit for the first.
    pub after: Option<i64>,
    /// Most recoveries to return (default 100). 0 counts as 1 and a
    /// value above 100 as 100; the database may return fewer.
    pub limit: Option<u64>,
}

/// The query of approving or refusing a recovery: which one was reviewed.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[doc(hidden)]
pub struct RecoveryReviewQuery {
    /// The `started_at` of the recovery as the pending list showed it.
    #[param(example = "2026-11-26T09:30:00Z")]
    pub started_at: DateTime<Utc>,
}

/// The answer to an approved recovery.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct RecoveryApproved {
    /// Always true.
    #[schema(example = true)]
    ok: bool,
    /// How many of the account's portal sessions were signed out:
    /// browser, clerk and player sessions alike. Elevated sessions and
    /// OpenID tokens are revoked too but not counted.
    #[schema(example = 2)]
    revoked_sessions: u64,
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

/// The answer to a caller the provisioner check refused.
#[doc(hidden)]
pub fn caller_refused(refusal: CallerRefusal) -> Response {
    refusal.answer(|status| match status {
        StatusCode::UNAUTHORIZED => json_auth_error(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "Sign in to continue.",
        ),
        StatusCode::FORBIDDEN => json_auth_error(
            StatusCode::FORBIDDEN,
            "forbidden",
            "You do not have access to this resource.",
        ),
        _ => unavailable(),
    })
}

/// The client's throttle key for cancel links.
#[doc(hidden)]
pub fn cancel_throttle_key(client: &str) -> String {
    format!("recovery-cancel:{client}")
}

/// Mails the notice a recovery sends when it starts or a day passes, with
/// its cancel link, to the patron, taken by one sweeper only. A notice
/// that could not be queued is given back, so the next sweep sends it.
///
/// # Arguments
///
/// * `state` - Daemon state.
/// * `library` - The library, taken under an admission permit the caller
///   holds.
/// * `request` - The pending recovery.
pub(crate) async fn send_notices(
    state: &AppState,
    library: &LibraryStore,
    request: &RecoveryRequest,
) {
    let now = Utc::now();
    match library
        .take_recovery_notice(request.user_id, request.started_at, now)
        .await
    {
        Ok(true) => {
            if let Err(_) | Ok(Err(_)) = crate::account_mail::queue_into(
                state,
                library,
                AccountMailKind::RecoveryStarted,
                request.user_id,
                &request.email,
                None,
            )
            .await
            {
                warn!(
                    user_id = request.user_id,
                    "could not queue a recovery notice"
                );
                if let Err(err) = library
                    .release_recovery_notice(request.user_id, request.started_at, now)
                    .await
                {
                    warn!(user_id = request.user_id, error = %err, "could not give back a recovery notice");
                }
            }
        }
        Ok(false) => {}
        Err(err) => {
            warn!(user_id = request.user_id, error = %err, "could not take a recovery notice");
        }
    }
}

/// Tells every other Owner with a verified address that an Administrator
/// or Owner started a recovery, once per recovery: the alerts are claimed
/// for one sweeper and recorded as sent only when every one was queued,
/// so one that could not be queued is sent again by a later sweep. A
/// Member's recovery needs no alert and is recorded as done.
///
/// # Arguments
///
/// * `state` - Daemon state.
/// * `library` - The library, taken under an admission permit the caller
///   holds.
/// * `request` - The pending recovery.
pub(crate) async fn alert_owners(
    state: &AppState,
    library: &LibraryStore,
    request: &RecoveryRequest,
) {
    let now = Utc::now();
    match library
        .claim_owner_alerts(request.user_id, request.started_at, now)
        .await
    {
        Ok(true) => {}
        Ok(false) => return,
        Err(err) => {
            warn!(user_id = request.user_id, error = %err, "could not claim a recovery's Owner alerts");
            return;
        }
    }
    let sent = queue_owner_alerts(state, library, request).await;
    match library
        .finish_owner_alerts(request.user_id, request.started_at, now, sent, Utc::now())
        .await
    {
        Ok(true) => {}
        // A sweep took the claim over after its lease ran out; it records
        // the outcome.
        Ok(false) => {
            warn!(
                user_id = request.user_id,
                "a recovery's Owner alert claim was taken over"
            )
        }
        Err(err) => {
            warn!(user_id = request.user_id, error = %err, "could not record a recovery's Owner alerts")
        }
    }
}

/// Queues the Owner alerts of [`alert_owners`].
///
/// # Returns
///
/// True when every alert the recovery needs was queued (or it needs
/// none).
async fn queue_owner_alerts(
    state: &AppState,
    library: &LibraryStore,
    request: &RecoveryRequest,
) -> bool {
    // Whether the recovery owes alerts follows the role it started as, so
    // a role change before a retry does not drop them.
    if request.started_as == UserRole::Member {
        return true;
    }
    let mut sent = true;
    let mut after = None;
    loop {
        let owners = match library.verified_owners_after(after, 100).await {
            Ok(owners) => owners,
            Err(err) => {
                warn!(error = %err, "could not list the Owners to tell of a recovery");
                return false;
            }
        };
        let Some(last) = owners.last() else {
            return sent;
        };
        after = Some(last.id);
        for owner in owners.iter().filter(|owner| owner.id != request.user_id) {
            let Some(address) = owner.email.as_deref() else {
                continue;
            };
            match crate::account_mail::queue_into(
                state,
                library,
                AccountMailKind::RecoveryAlert,
                owner.id,
                address,
                Some(request.user_id),
            )
            .await
            {
                Ok(Ok(_)) => {}
                // Account mail is off, so no account mail goes out; the
                // alert is not owed later.
                Ok(Err(_)) => {}
                Err(_) => {
                    warn!(owner = owner.id, "could not queue a recovery alert");
                    sent = false;
                }
            }
        }
    }
}

/// After a recovery completed: clears the account's password lockout and
/// mails the patron that it completed. The caller holds an admission
/// permit and completed the recovery in `library`, taken under it, so the
/// notice lands on the store that changed.
async fn completed(state: &AppState, library: &LibraryStore, done: &CompletedRecovery) {
    state
        .auth_snapshot()
        .await
        .clear_login_failures(&password_throttle_key(done.notice.user_id))
        .await;
    send_completed_notice(state, library, &done.notice).await;
}

/// Queues an owed recovery-completed notice, at least once: the batch that
/// completed the recovery recorded it as owed, and it stays owed until the
/// mail queue takes it (or account mail is turned off), so a failed queue
/// is retried by a later sweep ([`sweep_once`]) once its claim's lease is
/// over, without repeating the recovery.
///
/// # Arguments
///
/// * `state` - Daemon state.
/// * `library` - The library, taken under an admission permit the caller
///   holds.
/// * `notice` - The owed notice.
async fn send_completed_notice(
    state: &AppState,
    library: &LibraryStore,
    notice: &OwedRecoveryNotice,
) {
    let user_id = notice.user_id;
    let claimed_at = Utc::now();
    match library.claim_recovery_notice(notice, claimed_at).await {
        Ok(true) => {}
        // Another sender holds it, or it was sent already.
        Ok(false) => return,
        Err(err) => {
            warn!(user_id, error = %err, "could not claim a recovery-completed notice");
            return;
        }
    }
    let owed = match crate::account_mail::queue_into(
        state,
        library,
        AccountMailKind::RecoveryCompleted,
        user_id,
        &notice.email,
        None,
    )
    .await
    {
        Ok(Ok(_)) => false,
        // Account mail is off, so no account mail goes out; the notice is
        // not owed later.
        Ok(Err(crate::account_mail::NotReady::NotConfigured)) => {
            warn!(
                user_id,
                "account mail is off; the recovery-completed notice was not sent"
            );
            false
        }
        // The notifier may be loading or being reinstalled: try again.
        Ok(Err(
            why @ (crate::account_mail::NotReady::NotifierMissing
            | crate::account_mail::NotReady::NoPublicOrigin),
        )) => {
            warn!(user_id, reason = ?why, "account mail is not ready; the recovery-completed notice stays owed");
            true
        }
        Err(_) => {
            warn!(user_id, "could not queue the recovery-completed notice");
            true
        }
    };
    if owed {
        // The claim is left in place, so the next try waits out its lease
        // instead of retrying on every sweep.
        return;
    }
    match library
        .finish_recovery_notice(notice, claimed_at, true)
        .await
    {
        Ok(true) => {}
        Ok(false) => warn!(
            user_id,
            "a recovery-completed notice's claim was taken over"
        ),
        Err(err) => {
            warn!(user_id, error = %err, "could not record a recovery-completed notice")
        }
    }
}

/// Cancels the user's pending recovery for a sign-in, before its session
/// is issued.
///
/// # Errors
///
/// An error when the recovery could not be read or cancelled; the
/// sign-in then fails, so a sign-in never leaves a recovery pending.
pub(crate) async fn cancel_on_sign_in(
    library: &LibraryStore,
    user_id: i64,
) -> bookclerk_library::Result<()> {
    library
        .cancel_recovery_on_sign_in(user_id)
        .await
        .inspect_err(|err| {
            warn!(user_id, error = %err, "a sign-in could not cancel a pending recovery");
        })?;
    Ok(())
}

/// One pass of the recovery sweep, run with the notification sweep:
/// completes the recoveries whose wait is over and mails the daily
/// notices of the others. The caller holds an admission permit and took
/// `library` under it, so the writes and the mail they send land on one
/// store.
///
/// # Errors
///
/// An error when the library cannot be read.
#[doc(hidden)]
pub async fn sweep_once(
    state: &AppState,
    library: &LibraryStore,
    batch: u64,
) -> anyhow::Result<()> {
    let now = Utc::now();
    for user_id in library.due_recoveries(now, batch).await? {
        match library
            .complete_recovery(user_id, &RecoveryCompletion::Delay, now)
            .await
        {
            Ok(Some(done)) => completed(state, library, &done).await,
            Ok(None) => {}
            Err(err) => warn!(user_id, error = %err, "could not complete a recovery"),
        }
    }
    // Completed notices a failed queue left owed.
    // A failed read here must not hold up the pending recoveries' notices
    // below, which are what let a patron cancel a recovery.
    match library.owed_recovery_notices(now, batch).await {
        Ok(owed) => {
            for notice in owed {
                send_completed_notice(state, library, &notice).await;
            }
        }
        Err(err) => warn!(error = %err, "could not read the owed recovery-completed notices"),
    }
    for request in library.recoveries_due_a_notice(now, batch).await? {
        send_notices(state, library, &request).await;
    }
    for request in library.recoveries_awaiting_alerts(now, batch).await? {
        alert_owners(state, library, &request).await;
    }
    Ok(())
}

/// Cancels a recovery from the link in one of its notices, without
/// signing in. The answer is the same whether or not the link cancelled
/// anything.
///
/// Access: anyone holding the link; a link that cancels nothing counts
/// toward a per-client limit.
#[utoipa::path(
    post,
    path = "/api/auth/recovery/cancel",
    request_body = RecoveryCancelBody,
    responses(
        (status = 200, description = "Done; any recovery the link names is cancelled.", body = RecoveryCancelDone),
        (status = 400, description = "The body is not one object whose only key is a 64-character lowercase hex `token` (`bad_request`).", body = crate::http_error::ErrorJson),
        (status = 415, description = "The body is not sent as `application/json`.", body = crate::http_error::ErrorJson),
        (status = 429, description = "Too many links from this client cancelled nothing; retry after `Retry-After` seconds.", body = crate::auth::LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
        (status = 500, description = "The library could not be read or written.", body = crate::http_error::ErrorJson),
    ),
)]
#[doc(hidden)]
pub async fn post_recovery_cancel(
    State(state): State<Arc<AppState>>,
    ClientIp(client): ClientIp,
    body: Result<Json<RecoveryCancelLink>, JsonRejection>,
) -> Response {
    let auth = state.auth_snapshot().await;
    let key = cancel_throttle_key(&client);
    if let Some(retry_after) = auth.login_throttle_check(&key).await {
        return too_many_requests(retry_after);
    }
    let token = match body {
        Ok(Json(body)) => match body.validate() {
            Ok(token) => token,
            Err(_) => {
                return json_auth_error(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "This cancel link is not valid.",
                )
            }
        },
        Err(rejection) => return refused(&rejection),
    };
    let library = state.library_snapshot().await;
    match library.cancel_recovery_by_link(&token).await {
        Ok(Some(_)) => {}
        Ok(None) => {
            let _ = auth.record_login_failure(&key).await;
        }
        Err(_) => return unavailable(),
    }
    Json(RecoveryCancelDone { ok: true }).into_response()
}

/// The provisioner and the user a queue route acts on, checked: the
/// caller may provision that user, and an Administrator's
/// `manage_members` switch is on.
///
/// # Errors
///
/// Returns the error response (status and JSON body) when the caller is refused, the request is invalid or the store fails.
#[doc(hidden)]
pub async fn target(
    state: &AppState,
    headers: &HeaderMap,
    user_id: i64,
) -> Result<(crate::auth::Provisioner, UserRecord, LibraryStore), Response> {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    let actor = authorize_provisioner(state, &auth, headers, &library)
        .await
        .map_err(caller_refused)?;
    let user = match library.get_user(user_id).await {
        Ok(Some(user)) => user,
        Ok(None) => {
            return Err(json_auth_error(
                StatusCode::NOT_FOUND,
                "not_found",
                "No such user.",
            ))
        }
        Err(_) => return Err(unavailable()),
    };
    if !actor.can_provision_target(user.role, user_id) {
        return Err(json_auth_error(
            StatusCode::FORBIDDEN,
            "forbidden",
            "You may not approve or refuse this user's recovery.",
        ));
    }
    require_admin_control(&library, actor, AdminControl::ManageMembers)
        .await
        .map_err(|status| caller_refused(status.into()))?;
    Ok((actor, user, library))
}

/// The `409` for a recovery that started again since it was reviewed.
#[doc(hidden)]
pub fn recovery_changed() -> Response {
    json_auth_error(
        StatusCode::CONFLICT,
        "recovery_changed",
        "This recovery started again, or the account changed role, since it was reviewed. \
         Refresh the list and review it again.",
    )
}

/// The `404` for a user with no pending recovery.
#[doc(hidden)]
pub fn no_recovery() -> Response {
    json_auth_error(
        StatusCode::NOT_FOUND,
        "no_recovery",
        "This user has no pending recovery.",
    )
}

/// Pending recoveries, by user id, with whether the caller may approve or
/// refuse each.
///
/// Access: the operator, an Owner or an Administrator.
#[utoipa::path(
    get,
    path = "/api/users/recoveries",
    params(RecoveryPageQuery),
    security(("operatorToken" = []), ("operatorSession" = []), ("portalSession" = [])),
    responses(
        (status = 400, description = "The query is malformed: `after` or `limit` is not a non-negative integer.", body = String, content_type = "text/plain", example = json!("Failed to deserialize query string: invalid digit found in string")),
        (status = 200, description = "One page of pending recoveries.", body = PendingRecoveryPage),
        (status = 401, description = "The caller is not signed in.", body = crate::http_error::ErrorJson),
        (status = 403, description = "The caller is a Member.", body = crate::http_error::ErrorJson),
        (status = 500, description = "The library could not be read.", body = crate::http_error::ErrorJson),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds.", body = crate::http_error::ErrorJson, headers(("Retry-After" = u64, description = "Seconds to wait before asking again."))),
    ),
)]
#[doc(hidden)]
pub async fn get_recoveries(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<RecoveryPageQuery>,
) -> Response {
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    let actor = match authorize_provisioner(&state, &auth, &headers, &library).await {
        Ok(actor) => actor,
        Err(refusal) => return caller_refused(refusal),
    };
    let limit = query
        .limit
        .unwrap_or(MAX_RECOVERY_PAGE)
        .clamp(1, MAX_RECOVERY_PAGE);
    let page = match library.pending_recoveries(query.after, limit).await {
        Ok(page) => page,
        Err(_) => return unavailable(),
    };
    let next_after = page.last().map(|request| request.user_id);
    let may_manage = require_admin_control(&library, actor, AdminControl::ManageMembers)
        .await
        .is_ok();
    let mut recoveries = Vec::with_capacity(page.len());
    for request in page {
        let Ok(Some(user)) = library.get_user(request.user_id).await else {
            continue;
        };
        let completes_at = request.completes_at_for(user.role);
        recoveries.push(PendingRecovery {
            user_id: request.user_id,
            display_name: user.display_name.clone(),
            role: user.role.as_str().to_owned(),
            email: request.email,
            started_at: request.started_at,
            completes_at,
            actionable: may_manage && actor.can_provision_target(user.role, user.id),
        });
    }
    Json(PendingRecoveryPage {
        recoveries,
        next_after,
    })
    .into_response()
}

/// Approves a user's pending recovery: sets the password it was started
/// with, removes the account's authenticator, passkeys and recovery
/// codes, signs every device out and mails the patron.
///
/// Access: under the provisioning rules: the operator or an elevated
/// Owner for an Owner, an Owner for an Administrator or Member, and an
/// Administrator (with `manage_members` on) for a Member. Nobody approves
/// their own.
#[utoipa::path(
    post,
    path = "/api/users/{id}/recovery/approve",
    params(("id" = i64, Path, description = "User id."), RecoveryReviewQuery),
    security(("operatorToken" = []), ("operatorSession" = []), ("portalSession" = [])),
    responses(
        (status = 400, description = "The query is malformed: `started_at` is missing or not an RFC 3339 time.", body = String, content_type = "text/plain", example = json!("Failed to deserialize query string: missing field `started_at`")),
        (status = 200, description = "The recovery completed.", body = RecoveryApproved),
        (status = 401, description = "The caller is not signed in.", body = crate::http_error::ErrorJson),
        (status = 403, description = "The caller may not approve this user's recovery.", body = crate::http_error::ErrorJson),
        (status = 404, description = "No such user (`not_found`), or the user has no pending recovery (`no_recovery`).", body = crate::http_error::ErrorJson),
        (status = 409, description = "The pending recovery is not the one reviewed: it started again since (`recovery_changed`; refresh the list), or it can no longer complete: the account was disabled, no longer has the address it started from, verified, or changed role after the approval's permission check (`recovery_stale`). Who may approve is decided by the account's role at that check, not the role the list showed.", body = crate::http_error::ErrorJson, example = json!({"error": "recovery_stale", "message": "This recovery can no longer complete: the account is disabled, changed role or no longer has the address it started from. Refuse it instead.", "status": 409})),
        (status = 500, description = "The library could not be read or written.", body = crate::http_error::ErrorJson),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds.", body = crate::http_error::ErrorJson, headers(("Retry-After" = u64, description = "Seconds to wait before asking again."))),
    ),
)]
#[doc(hidden)]
pub async fn post_recovery_approve(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(user_id): Path<i64>,
    Query(review): Query<RecoveryReviewQuery>,
) -> Response {
    // Hold off a database swap from the snapshot through the completed
    // notice, so the notice lands on the store the recovery changed.
    let Ok(_permit) = crate::jobs::admission_permit(&state).await else {
        return unavailable();
    };
    let (actor, user, library) = match target(&state, &headers, user_id).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    let request = match library.recovery_request(user_id).await {
        Ok(Some(request)) => request,
        Ok(None) => return no_recovery(),
        Err(_) => return unavailable(),
    };
    if request.started_at != review.started_at {
        return recovery_changed();
    }
    match library
        .complete_recovery(
            user_id,
            &RecoveryCompletion::Approved {
                actor: actor.audit_actor(),
                started_at: review.started_at,
                role: user.role,
            },
            Utc::now(),
        )
        .await
    {
        Ok(Some(done)) => {
            completed(&state, &library, &done).await;
            Json(RecoveryApproved {
                ok: true,
                revoked_sessions: done.revoked_sessions,
            })
            .into_response()
        }
        Ok(None) => match library.recovery_request(user_id).await {
            Ok(None) => no_recovery(),
            Ok(Some(now_pending)) if now_pending.started_at != review.started_at => {
                recovery_changed()
            }
            Ok(Some(_)) => json_auth_error(
                StatusCode::CONFLICT,
                "recovery_stale",
                "This recovery can no longer complete: the account is disabled, changed role \
                 or no longer has the address it started from. Refuse it instead.",
            ),
            Err(_) => unavailable(),
        },
        Err(_) => unavailable(),
    }
}

/// Refuses a user's pending recovery; nothing about the account changes.
///
/// Access: as for approving.
#[utoipa::path(
    delete,
    path = "/api/users/{id}/recovery",
    params(("id" = i64, Path, description = "User id."), RecoveryReviewQuery),
    security(("operatorToken" = []), ("operatorSession" = []), ("portalSession" = [])),
    responses(
        (status = 400, description = "The query is malformed: `started_at` is missing or not an RFC 3339 time.", body = String, content_type = "text/plain", example = json!("Failed to deserialize query string: missing field `started_at`")),
        (status = 204, description = "The recovery was refused."),
        (status = 401, description = "The caller is not signed in.", body = crate::http_error::ErrorJson),
        (status = 403, description = "The caller may not refuse this user's recovery.", body = crate::http_error::ErrorJson),
        (status = 404, description = "No such user (`not_found`), or the user has no pending recovery (`no_recovery`).", body = crate::http_error::ErrorJson),
        (status = 409, description = "The pending recovery is not the one reviewed: it started again since, or the account changed role after the refusal's permission check (`recovery_changed`; refresh the list). Who may refuse is decided by the account's role at that check, not the role the list showed.", body = crate::http_error::ErrorJson, example = json!({"error": "recovery_changed", "message": "This recovery started again, or the account changed role, since it was reviewed. Refresh the list and review it again.", "status": 409})),
        (status = 500, description = "The library could not be written.", body = crate::http_error::ErrorJson),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds.", body = crate::http_error::ErrorJson, headers(("Retry-After" = u64, description = "Seconds to wait before asking again."))),
    ),
)]
#[doc(hidden)]
pub async fn delete_recovery(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(user_id): Path<i64>,
    Query(review): Query<RecoveryReviewQuery>,
) -> Response {
    let (actor, user, library) = match target(&state, &headers, user_id).await {
        Ok(found) => found,
        Err(response) => return response,
    };
    match library
        .refuse_recovery(user_id, &actor.audit_actor(), review.started_at, user.role)
        .await
    {
        Ok(RecoveryRefusal::Refused) => StatusCode::NO_CONTENT.into_response(),
        Ok(RecoveryRefusal::NoRecovery) => no_recovery(),
        Ok(RecoveryRefusal::Changed) => recovery_changed(),
        Err(_) => unavailable(),
    }
}

/// The library's delayed self-recovery policy.
///
/// Access: the operator or an Owner.
#[utoipa::path(
    get,
    path = "/api/auth/recovery-policy",
    responses(
        (status = 200, description = "The waits, in days; 0 means off.", body = RecoveryPolicyJson),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller is neither the operator nor an Owner."),
        (status = 500, description = "The library could not be read.", body = crate::http_error::ErrorJson),
    ),
)]
#[doc(hidden)]
pub async fn get_recovery_policy(State(state): State<Arc<AppState>>) -> Response {
    let library = state.library_snapshot().await;
    match library.recovery_policy().await {
        Ok(policy) => Json(RecoveryPolicyJson::from(policy)).into_response(),
        Err(_) => unavailable(),
    }
}

/// Sets the library's delayed self-recovery policy. Recoveries already
/// started keep the wait they started with.
///
/// Access: the operator or an Owner.
#[utoipa::path(
    put,
    path = "/api/auth/recovery-policy",
    request_body = RecoveryPolicyJson,
    responses(
        (status = 200, description = "The policy after the change.", body = RecoveryPolicyJson),
        (status = 400, description = "A wait is above 90 days, or the body is malformed (`bad_request`).", body = crate::http_error::ErrorJson),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The caller is neither the operator nor an Owner."),
        (status = 415, description = "The body is not sent as `application/json`.", body = crate::http_error::ErrorJson),
        (status = 500, description = "The library could not be written.", body = crate::http_error::ErrorJson),
    ),
)]
#[doc(hidden)]
pub async fn put_recovery_policy(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    body: Result<Json<RecoveryPolicyRequest>, JsonRejection>,
) -> Response {
    let body = match body {
        Ok(Json(body)) => body,
        Err(rejection) => return refused(&rejection),
    };
    let policy = match body.validate() {
        Ok(policy) => policy,
        Err(_) => {
            return json_auth_error(
                StatusCode::BAD_REQUEST,
                "bad_request",
                format!("Each wait must be 0 to {MAX_RECOVERY_DELAY_DAYS} days."),
            )
        }
    };
    let auth = state.auth_snapshot().await;
    let library = state.library_snapshot().await;
    let actor = match authorize_provisioner(&state, &auth, &headers, &library).await {
        Ok(actor) => actor,
        Err(refusal) => return caller_refused(refusal),
    };
    match library
        .set_recovery_policy(policy, &actor.audit_actor())
        .await
    {
        Ok(()) => Json(RecoveryPolicyJson::from(policy)).into_response(),
        Err(_) => unavailable(),
    }
}
