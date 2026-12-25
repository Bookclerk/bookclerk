//! The identity route: how a program on this computer checks that the
//! daemon on a loopback port is its own library's.
//!
//! The CLI sends the operator token to a loopback port, where any program
//! could be listening while the daemon is not. So it asks here first, with
//! a fresh random challenge and without the token, and only a daemon with
//! the same library key gives the right answer. The proof and what it
//! covers are [`bookclerk_library::local_identity`].

use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::{Extension, Json};
use bookclerk_library::local_identity::{prove_local_identity, IdentityChallenge};
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::auth::is_direct_loopback_handoff;
use bookclerkd_core::node_transport::LocalAddr;

/// What a local program asks the daemon to prove itself with.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct IdentityRequest {
    /// 32 fresh random bytes as 64 lowercase hex digits.
    #[schema(example = "5f0c2e7a9b1d4f8830c6a2e41b7d95f3085ac1e6d27b49f0c3a8165e9d42b70f")]
    challenge: String,
}

/// The daemon's proof that it holds the library's key.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct IdentityProof {
    /// HMAC-SHA256 over the challenge, the address the daemon was reached
    /// at and its node id, as 64 lowercase hex digits.
    #[schema(example = "a41d7c0be9f25836d17e4ab09c63f8512de07b94c6a13f58e2b0d9477c1f6a3e")]
    proof: String,
}

/// Proves to a program on this computer that this daemon is its library's.
///
/// A program that holds the library key can check the proof before it sends
/// the operator token to a loopback port. Needs no sign-in and gives
/// nothing away: the answer is of use only to a program that already holds
/// the key, and only for this challenge and address. Answered only on a
/// direct loopback connection.
#[utoipa::path(
    post,
    path = "/api/local/identity",
    request_body = IdentityRequest,
    responses(
        (status = 200, description = "The proof for this challenge.", body = IdentityProof),
        (status = 400, description = "The challenge is not 64 lowercase hex digits."),
        (status = 403, description = "The request did not come straight from loopback."),
        (status = 500, description = "The library key or the node identity is not available."),
    ),
)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub(crate) async fn post_local_identity(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    local: Option<Extension<LocalAddr>>,
    headers: HeaderMap,
    Json(body): Json<IdentityRequest>,
) -> Result<Json<IdentityProof>, StatusCode> {
    // The desktop window's in-process requests have no local address.
    let Some(Extension(LocalAddr(local))) = local else {
        return Err(StatusCode::FORBIDDEN);
    };
    if !is_direct_loopback_handoff(peer, &headers) {
        tracing::warn!(%peer, "identity challenge refused from a non-direct-loopback peer");
        return Err(StatusCode::FORBIDDEN);
    }
    let challenge = IdentityChallenge::parse(&body.challenge).ok_or(StatusCode::BAD_REQUEST)?;
    let key = bookclerk_library::require_master_key(None).map_err(|err| {
        tracing::error!(error = %err, "no library key to prove this daemon's identity with");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    let files_dir = state.config.read().await.paths().files_dir.clone();
    let node = bookclerk_control_plane::node_identity(&files_dir).map_err(|err| {
        tracing::error!(error = %err, "no node identity to prove this daemon's identity with");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    Ok(Json(IdentityProof {
        proof: prove_local_identity(&key, &node.node_id, &challenge, local),
    }))
}
