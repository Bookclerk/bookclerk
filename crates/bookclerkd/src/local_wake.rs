//! The local wake route: how a `bookclerk` CLI command on this machine
//! tells the daemon that it committed work the daemon's workers wait for.
//!
//! The daemon's background workers wait on
//! [`bookclerk_library::commit_signal`] watches, which only this process's
//! own commits move. A job the CLI queues from its own process would
//! otherwise wait for the workers' backstop (about a minute). After a
//! write, the CLI sends the topics its commits signalled
//! ([`bookclerk_library::commit_signal::take_local_commits`]) to
//! `POST /api/local/wake`, and the handler signals them here as if the
//! daemon had committed the rows itself.
//!
//! A wake is a hint, never a message: it carries no row, the woken worker
//! re-reads the database, and a lost wake only delays work until the next
//! backstop pass. The jobs and events in the database stay the source of
//! truth.
//!
//! The route takes the operator token as a Bearer header (never a
//! session cookie, which a browser could send) and only a direct
//! loopback connection, like the tray hand-off. Wrong tokens count toward
//! the sign-in throttle. The body is read with the JSON extractor as a
//! [`WakeRequest`], the type the `local_wake_request` fuzz target drives
//! through [`commit_signal::parse_wake_request`].

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_library::commit_signal::{self, CommitTopic, WakeRequest};

use crate::api::AppState;
use crate::auth::{
    authorize_operator_bearer_only, is_direct_loopback_handoff, too_many_requests, ClientIp,
};

/// Wakes this daemon's workers for commits a local CLI command made.
///
/// A hint only: the workers re-read the database, so a wake for work that
/// is gone costs one pass, and a lost wake delays work until the next
/// backstop pass (about a minute). Takes the operator token as a Bearer
/// header from a direct loopback connection only. With operator
/// authentication off, any direct loopback caller may wake the workers.
///
/// # Errors
///
/// Returns 403 when the request is not a direct loopback call, 401 when
/// the Bearer token is missing or wrong, 429 when this client is locked
/// out after failed attempts. The JSON extractor answers 400, 415 or 422
/// for a body that is not a `WakeRequest`.
#[utoipa::path(
    post,
    path = "/api/local/wake",
    security(("operatorToken" = [])),
    request_body = WakeRequest,
    responses(
        (status = 204, description = "The workers of the named topics were woken."),
        (status = 401, description = "The Bearer token is missing or wrong."),
        (status = 403, description = "The request did not come straight from loopback."),
        (status = 429, description = "Too many failed attempts from this client; retry after `Retry-After` seconds.", body = crate::auth::LoginThrottled, headers(("Retry-After" = u64, description = "Seconds to wait before retrying.")), example = json!({"error": "too_many_requests", "message": "Too many failed login attempts. Try again in 45 seconds.", "status": 429, "retry_after_secs": 45})),
    ),
)]
pub(crate) async fn post_local_wake(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    ClientIp(client_key): ClientIp,
    headers: HeaderMap,
    Json(body): Json<WakeRequest>,
) -> Result<Response, StatusCode> {
    if !is_direct_loopback_handoff(addr, &headers) {
        tracing::warn!(%addr, "local wake refused from a non-direct-loopback peer");
        return Err(StatusCode::FORBIDDEN);
    }
    let auth = state.auth_snapshot().await;
    if auth.enabled {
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
    }
    let topics = body.topic_set();
    tracing::debug!(
        topics = ?topics.iter().map(CommitTopic::as_str).collect::<Vec<_>>(),
        "local wake"
    );
    commit_signal::signal(topics);
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
#[path = "local_wake_tests.rs"]
mod tests;
