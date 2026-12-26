//! Branch-node enrollment over HTTP.
//!
//! `/api/config/node-invites` lets a signed-in user mint, list, and revoke
//! enrollment links (the library decides who may act for whom). A minted
//! link's secret appears once, in the `url` fragment of the mint response;
//! it is never logged.
//!
//! The invite list is the SPA's "Add a branch" dialog too; a mint answer is
//! `Cache-Control: no-store`.
//!
//! `DELETE /api/config/node-credentials/{node_id}` revokes an enrolled
//! host's credential: the operator or an Owner for any host, anyone else
//! for the hosts they own.
//!
//! `/api/config/branch-enrollment` reads and toggles the library's
//! branch-enrollment switch (`core.branch_enrollment`). Any signed-in user may
//! read it; only the operator or an active Owner may change it.
//!
//! `POST /api/node/v1/enroll` redeems a link. It sits outside the cookie and
//! operator auth layers (the link secret is the credential) and is never
//! disabled by `auth.enabled = false`; [`transport::classify_transport`]
//! runs before the body is read.
//!
//! `GET /api/clerk/v1/connect` is a clerk's live link ([`clerk_socket`]),
//! held with a library card rather than a node key.
//!
//! `GET /api/node/v1/connect` is the branch-node WebSocket ([`ws`]); it also
//! sits outside those layers and authenticates with the node's enrolled
//! Ed25519 key. `GET /api/node/v1/artifacts/{sha256}` (`artifacts`)
//! serves owner plugin archives to nodes on a node-signed request.
//! `PUT /api/node/v1/uploads/{id}/files/{n}` and `POST .../commit`
//! ([`uploads`]) receive a host's acquired files as streams under a sealed
//! upload token and write them straight to this node's destinations.

mod artifacts;
pub mod branch;
pub mod clerk;
#[doc(hidden)]
pub mod clerk_socket;
#[doc(hidden)]
pub mod copies;
mod frame_budget;
#[doc(hidden)]
pub mod host_accounts;
mod host_catalog;
mod host_interlibrary;
#[doc(hidden)]
pub mod host_linked_feed;
mod host_lookup;
#[doc(hidden)]
pub mod host_person;
mod host_requests;
mod host_results;
mod host_window;
#[doc(hidden)]
pub mod offers;
pub mod tls;
pub use bookclerkd_core::node_transport as transport;
#[doc(hidden)]
pub mod uploads;
mod wakes;
#[doc(hidden)]
pub mod work;
pub mod ws;

use std::sync::Arc;
use utoipa_axum::{router::OpenApiRouter, routes};

use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use bookclerk_control_plane::{
    confirm_branch, library_identity, list_enrollment_links, load_branch_enrollment,
    mint_enrollment_link_after, redeem_enrollment_link, revoke_enrollment_link,
    revoke_node_credential, set_branch_enrollment_enabled, verify_library_owner, verify_node_owner,
    ConfigActor, EnrollmentActor, EnrollmentLink, MintCheck, NodeCredential, RedeemProof,
    RedeemRequest,
};
use bookclerk_library::LibraryError;
use bookclerk_node_proto::{
    parse_invite_enroll, ConnectionType, EnrollAnswerContext, InviteEnrollAnswer,
    PostBranchConfirm, PostNodeInvite,
};
use serde::{Deserialize, Serialize};

pub(crate) use bookclerkd_core::node_gate::check_transport;

use crate::api::AppState;
use crate::auth::UserCaller;
use crate::config_authority::events_error;

/// Library actor for an HTTP caller.
fn actor(caller: UserCaller) -> EnrollmentActor {
    match caller {
        UserCaller::Operator => EnrollmentActor::Operator {
            id: "operator".into(),
        },
        UserCaller::User { user_id } => EnrollmentActor::User { user_id },
    }
}

/// JSON for one link; never the secret or its hash.
fn link_json(link: &EnrollmentLink) -> EnrollmentLinkView {
    EnrollmentLinkView {
        link_id: link.link_id.clone(),
        for_user_id: link.for_user_id,
        label: link.label.clone(),
        created_by: link.created_by.clone(),
        created_at: link.created_at.clone(),
        expires_at: link.expires_at.clone(),
        redeemed_at: link.redeemed_at.clone(),
        redeemed_node_id: link.redeemed_node_id.clone(),
        revoked_at: link.revoked_at.clone(),
        state: link.state(chrono::Utc::now()),
    }
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// An enrollment link as the invites routes list it; never its secret.
pub struct EnrollmentLinkView {
    /// Public link id.
    #[schema(example = "9f2c7b1e4a8d3c6f0b5e2a7d4c1f8e3b")]
    pub link_id: String,
    /// User the enrolled node will belong to.
    #[schema(example = 7)]
    pub for_user_id: i64,
    /// Label shown in listings.
    #[schema(example = "Living-room NAS")]
    pub label: String,
    /// Audit id of whoever minted it (`operator` or `user:<id>`).
    #[schema(example = "user:7")]
    pub created_by: String,
    /// RFC 3339 mint time.
    #[schema(example = "2026-10-29T08:15:00Z")]
    pub created_at: String,
    /// RFC 3339 expiry.
    #[schema(example = "2026-10-30T08:15:00Z")]
    pub expires_at: String,
    /// RFC 3339 redeem time, once a host used it.
    #[schema(example = "2026-10-29T09:02:41Z")]
    pub redeemed_at: Option<String>,
    /// Node the redeem created.
    #[schema(example = "7d2b9e4c-1f3a-4b8d-9c6e-2a5f8b1d4e7c")]
    pub redeemed_node_id: Option<String>,
    /// RFC 3339 revoke time.
    #[schema(example = "2026-10-29T10:00:00Z")]
    pub revoked_at: Option<String>,
    /// `pending`, `redeemed`, `revoked`, or `expired` right now.
    #[schema(example = "pending")]
    pub state: &'static str,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body after an enrollment link was minted.
pub struct NodeInviteCreated {
    /// The link's record.
    pub link: EnrollmentLinkView,
    /// The full enrollment URL with the secret, shown once.
    #[schema(
        example = "https://books.example.com/enroll#bcn1.9f2c7b1e4a8d3c6f0b5e2a7d4c1f8e3b.kQ3nUj9Z2vY4xW8pT6rS1aB5cD7eF0gH2iJ4kL6mN8o.Nflg3bNZ7h6Q7aePwVccVzry1BxzaqtguKtJlkfPE0M"
    )]
    pub url: String,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body for `GET /api/config/node-invites`.
pub struct NodeInvitesResponse {
    /// The links the caller may see, newest first.
    pub links: Vec<EnrollmentLinkView>,
    /// How the caller can confirm making a link: empty for an Owner or
    /// Administrator who must set up a second factor first, `null` when
    /// nothing is asked.
    #[schema(example = json!(["totp", "passkey"]))]
    pub step_up: Option<Vec<branch::StepUpMethod>>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body after an enrollment link was revoked.
pub struct NodeInviteRevoked {
    /// The link, with `revoked_at` set.
    pub link: EnrollmentLinkView,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// A host's node credential as the credentials routes show it; never its keys.
pub struct NodeCredentialView {
    /// Branch node.
    #[schema(example = "7d2b9e4c-1f3a-4b8d-9c6e-2a5f8b1d4e7c")]
    pub node_id: String,
    /// Link that enrolled it.
    #[schema(example = "9f2c7b1e4a8d3c6f0b5e2a7d4c1f8e3b")]
    pub link_id: String,
    /// RFC 3339 enrollment time.
    #[schema(example = "2026-10-29T09:02:41Z")]
    pub enrolled_at: String,
    /// RFC 3339 revoke time.
    #[schema(example = "2026-11-02T18:30:00Z")]
    pub revoked_at: Option<String>,
    /// RFC 3339 time of the last authenticated connection.
    #[schema(example = "2026-11-02T18:29:12Z")]
    pub last_connected_at: Option<String>,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// JSON body after a host's credential was revoked.
pub struct NodeCredentialRevoked {
    /// The credential, with `revoked_at` set (revoking twice keeps the first time).
    pub credential: NodeCredentialView,
}

#[derive(Debug, Serialize, utoipa::ToSchema)]
/// The branch-enrollment switch.
pub struct BranchEnrollment {
    /// Whether branch nodes may enroll into this library.
    #[schema(example = true)]
    pub enabled: bool,
    /// Stored revision; `null` while the default (enabled) applies.
    #[schema(example = 3)]
    pub revision: Option<i64>,
}

/// `POST /api/config/node-invites`: mint an enrollment link. Any user may
/// mint one for themselves while branch enrollment is on; the operator or an
/// Owner may mint for any active user. A signed-in Owner or Administrator
/// confirms with a fresh second factor (`step_up`), as approving a branch
/// does.
///
/// # Arguments
///
/// * `caller` - Who is asking; decides whose links they may mint.
/// * `headers` - The request's headers, for the passkey check's origin.
/// * `body` - Owner, lifetime, and label of the new link, and the
///   confirmation.
///
/// # Returns
///
/// `{link, url}`; the secret appears once, in `url`.
///
/// # Errors
///
/// Returns 503 `node_api_pin_unavailable` in `self_signed` mode while the
/// certificate's SPKI pin cannot be read (nothing is minted), 403 or 429
/// when an Owner or Administrator is not confirmed, and an error response
/// when the library refuses the mint.
#[utoipa::path(
    post,
    path = "/api/config/node-invites",
    request_body = PostNodeInvite,
    responses(
        (status = 200, description = "The new link (shown once).", body = NodeInviteCreated),
        (status = 400, description = "The operator named no user, the ttl or label is out of range, or the user is disabled.", body = crate::http_error::ErrorMessage, examples(
            ("no_user" = (summary = "The operator gave no `user_id`.", value = json!({"error": "user_id is required: the operator has no user account"}))),
            ("ttl" = (summary = "The ttl is out of range.", value = json!({"error": "enrollment link ttl must be between 5 minutes and 7 days"}))),
            ("label" = (summary = "The label is too long or has control characters.", value = json!({"error": "enrollment link label must be at most 64 bytes without control characters"}))),
            ("user_disabled" = (summary = "The user the link is for is disabled.", value = json!({"error": "user 7 is disabled"}))),
        )),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The user may not mint a link for that user, branch enrollment is off, an Owner or Administrator is not confirmed (`step_up_required`, `step_up_failed`, or `step_up_unavailable` with no second factor set up), the session has no user account (the standard error body), or the user must enroll a second factor first (`mfa_enrollment_required`).", body = crate::http_error::ErrorAnswer, examples(
            ("other_user" = (summary = "A member asked for another user's link.", value = json!({"error": "only the operator or an Owner may mint an enrollment link for another user"}))),
            ("enrollment_disabled" = (summary = "Branch enrollment is switched off.", value = json!({"error": "branch enrollment is disabled for this library"}))),
            ("step_up_required" = (summary = "An Owner or Administrator sent no second factor.", value = json!({"error": "step_up_required", "detail": "confirm with your authenticator app or a passkey to let this branch join"}))),
            ("no_user" = (summary = "The session has no user account.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
            ("mfa_enrollment_required" = (summary = "The user must enroll a second factor first.", value = json!({"error": "mfa_enrollment_required", "message": "This server requires a passkey or authenticator app. Set one up to continue, or log out and finish later.", "status": 403}))),
        )),
        (status = 404, description = "No such user.", body = crate::http_error::ErrorMessage, example = json!({"error": "user 7 not found"})),
        (status = 429, description = "Too many wrong second factors; wait a few minutes.", body = crate::http_error::ErrorDetail, example = json!({"error": "step_up_locked", "detail": "too many wrong tries; wait a few minutes"})),
        (status = 500, description = "The library database could not be read or written.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
        (status = 503, description = "The node API's certificate pin is not available yet (`node_api_pin_unavailable`).", body = crate::http_error::ErrorMessage, example = json!({"error": "node_api_pin_unavailable"})),
    ),
)]
pub async fn post_node_invite(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    headers: HeaderMap,
    Json(body): Json<PostNodeInvite>,
) -> Result<Response, Response> {
    let for_user_id = match (body.user_id, caller) {
        (Some(user_id), _) | (None, UserCaller::User { user_id }) => user_id,
        (None, UserCaller::Operator) => {
            return Err(events_error(bookclerk_library::LibraryError::Invalid(
                "user_id is required: the operator has no user account".into(),
            )))
        }
    };
    // A self-signed owner pins its certificate in the link; resolve the pin
    // before minting so a link a host cannot verify is never created.
    let (origin, spki_pin) = {
        let cfg = state.config.read().await;
        let pin = if cfg.daemon.node_api.mode == bookclerk_config::NodeApiMode::SelfSigned {
            match bookclerk_config::read_node_api_spki_pin(&cfg.paths().files_dir) {
                Some(pin) => Some(pin),
                None => {
                    return Err((
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(crate::http_error::ErrorMessage::new(
                            "node_api_pin_unavailable",
                        )),
                    )
                        .into_response())
                }
            }
        } else {
            None
        };
        // The same origin the socket handshake verifies against, so a link
        // minted through any listener is signed for the origin it checks.
        (crate::origin::effective_origin_from_config(&cfg, None), pin)
    };
    let library = state.library_snapshot().await;
    // Whose authenticator code this used up, and its time step.
    let mut used_code = None;
    // The switch is read for the caller, who mints.
    let check = match caller {
        UserCaller::User { user_id } => {
            may_invite_branches(&library, user_id).await?;
            let user = branch::consenting_user(&state, caller).await?;
            used_code = branch::confirm_trusted_branch(&state, &headers, &user, body.step_up)
                .await?
                .map(|time_step| (user.id, time_step));
            if user.role.is_privileged() {
                MintCheck::Confirmed
            } else {
                MintCheck::NotAsked
            }
        }
        UserCaller::Operator => MintCheck::Confirmed,
    };
    let minted = match mint_enrollment_link_after(
        &library,
        &actor(caller),
        for_user_id,
        &body.label,
        body.ttl_secs.map(std::time::Duration::from_secs),
        check,
    )
    .await
    {
        Ok(minted) => minted,
        Err(err) => {
            // Nobody was given a link: the same code may try again.
            if let Some((user_id, time_step)) = used_code {
                let auth = state.auth_snapshot().await;
                auth.release_code_step(user_id, time_step).await;
            }
            return Err(events_error(err));
        }
    };
    let url = minted.url(&origin, spki_pin.as_deref());
    // Shown once: no cache may keep it.
    Ok(branch::no_store(
        Json(NodeInviteCreated {
            link: link_json(&minted.link),
            url: url.as_str().to_owned(),
        })
        .into_response(),
    ))
}

/// `GET /api/config/node-invites` query.
#[derive(Debug, Default, serde::Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub struct NodeInvitesQuery {
    /// Only the links for the calling user's own branches (an Owner's
    /// "Add a branch" dialog), even when the caller may see everyone's.
    #[serde(default)]
    mine: bool,
}

/// `GET /api/config/node-invites`: every link for the operator or an
/// Owner; the caller's own links for anyone else, and with `?mine=true`.
#[utoipa::path(
    get,
    path = "/api/config/node-invites",
    params(NodeInvitesQuery),
    responses(
        (status = 200, description = "Enrollment links the caller may see.", body = NodeInvitesResponse),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session has no user account (the standard error body), or the user must enroll a second factor first (`mfa_enrollment_required`).", body = crate::http_error::ErrorJson, examples(
            ("no_user" = (summary = "The session has no user account.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
            ("mfa_enrollment_required" = (summary = "The user must enroll a second factor first.", value = json!({"error": "mfa_enrollment_required", "message": "This server requires a passkey or authenticator app. Set one up to continue, or log out and finish later.", "status": 403}))),
        )),
        (status = 500, description = "The library database could not be read.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
// A handler: its doc comment is the OpenAPI description, so the error
// answers are documented in `responses` rather than an `# Errors` section.
#[allow(clippy::missing_errors_doc)]
pub async fn get_node_invites(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    Query(query): Query<NodeInvitesQuery>,
) -> Result<Json<NodeInvitesResponse>, Response> {
    let library = state.library_snapshot().await;
    let mut links = list_enrollment_links(&library, &actor(caller))
        .await
        .map_err(events_error)?;
    if query.mine {
        // The operator has no branches of its own.
        let own = match caller {
            UserCaller::User { user_id } => Some(user_id),
            UserCaller::Operator => None,
        };
        links.retain(|link| Some(link.for_user_id) == own);
    }
    let step_up = match caller {
        UserCaller::User { .. } => {
            let user = branch::consenting_user(&state, caller).await?;
            branch::branch_step_up_methods(&library, &user).await?
        }
        UserCaller::Operator => None,
    };
    Ok(Json(NodeInvitesResponse {
        links: links.iter().map(link_json).collect(),
        step_up,
    }))
}

/// `DELETE /api/config/node-invites/{id}`: revoke an unredeemed link.
#[utoipa::path(
    delete,
    path = "/api/config/node-invites/{id}",
    params(("id" = String, Path, description = "Link id.")),
    responses(
        (status = 200, description = "The link was revoked.", body = NodeInviteRevoked),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session has no user account (the standard error body), or the user must enroll a second factor first (`mfa_enrollment_required`).", body = crate::http_error::ErrorJson, examples(
            ("no_user" = (summary = "The session has no user account.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
            ("mfa_enrollment_required" = (summary = "The user must enroll a second factor first.", value = json!({"error": "mfa_enrollment_required", "message": "This server requires a passkey or authenticator app. Set one up to continue, or log out and finish later.", "status": 403}))),
        )),
        (status = 404, description = "No such link, or not one the caller may see.", body = crate::http_error::ErrorMessage, example = json!({"error": "enrollment link 5f1e2d3c4b5a69788796a5b4c3d2e1f0 not found"})),
        (status = 409, description = "The link was already redeemed; revoke the node instead.", body = crate::http_error::ErrorMessage, example = json!({"error": "enrollment link 5f1e2d3c4b5a69788796a5b4c3d2e1f0 was already redeemed; revoke the node instead"})),
        (status = 500, description = "The library database could not be read or written.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
// A handler: its doc comment is the OpenAPI description, so the error
// answers are documented in `responses` rather than an `# Errors` section.
#[allow(clippy::missing_errors_doc)]
pub async fn delete_node_invite(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    Path(link_id): Path<String>,
) -> Result<Json<NodeInviteRevoked>, Response> {
    let library = state.library_snapshot().await;
    let link = revoke_enrollment_link(&library, &actor(caller), link_id.trim())
        .await
        .map_err(events_error)?;
    Ok(Json(NodeInviteRevoked {
        link: link_json(&link),
    }))
}

/// The node API routes, before state and layers: each request carries its
/// own credential (a link secret, a node signature or an upload token), so
/// they sit outside the cookie and operator auth layers.
///
/// # Returns
///
/// The routes, which [`node_router`] serves and the OpenAPI document lists.
#[doc(hidden)]
pub fn node_routes() -> OpenApiRouter<Arc<AppState>> {
    OpenApiRouter::new()
        // The link secret is the credential; the transport policy runs first.
        .routes(routes!(post_enroll))
        // Joining with a sign-in: what the library says about itself, and
        // the redeem of an approved code (code + PKCE verifier).
        .routes(routes!(branch::get_info))
        .routes(routes!(branch::post_enroll_oauth))
        // A clerk sign-in's redeem of its approved code (code + PKCE
        // verifier) for a session token.
        .routes(routes!(clerk::post_clerk_token))
        // A clerk or a branch ending a card's or patron link's session:
        // the token is the credential, after the transport policy.
        .routes(routes!(clerk::post_clerk_session_sign_out))
        // A clerk's live link: its library card is the credential, after
        // the transport policy.
        .routes(routes!(clerk_socket::get_clerk_connect))
        // Branch-node socket: the node's Ed25519 key is the credential.
        .routes(routes!(ws::get_connect))
        // Owner plugin archives: a node-signed request is the credential.
        .routes(routes!(artifacts::get_artifact))
        // Streamed uploads from hosts: the sealed upload token is the
        // credential.
        .routes(routes!(uploads::put_file))
        .routes(routes!(uploads::post_commit))
        // A reader's download of a copy this library holds: the sealed
        // copy token is the credential.
        .routes(routes!(copies::get_file))
}

/// The node API routes, as every listener mounts them: outside the cookie
/// and operator auth layers.
pub fn node_router<S>(state: Arc<AppState>) -> axum::Router<S>
where
    S: Clone + Send + Sync + 'static,
{
    let (routes, _) = node_routes().split_for_parts();
    routes
        // The API deadline travels with the routes, so the TLS-only listener
        // (which has no other layers) also drops a client that stalls its
        // request body. An upgraded socket outlives it: only the upgrade
        // response is timed.
        .layer(axum::middleware::from_fn(
            crate::api::api_timeout_middleware,
        ))
        .with_state(state)
}

/// JSON for one host credential; public keys only.
fn credential_json(credential: &NodeCredential) -> NodeCredentialView {
    NodeCredentialView {
        node_id: credential.node_id.clone(),
        link_id: credential.link_id.clone(),
        enrolled_at: credential.enrolled_at.clone(),
        revoked_at: credential.revoked_at.clone(),
        last_connected_at: credential.last_connected_at.clone(),
    }
}

/// `DELETE /api/config/node-credentials/{node_id}`: revoke an enrolled
/// host's credential so it can no longer connect.
///
/// # Arguments
///
/// * `caller` - Who is asking; the operator or an Owner may revoke any host,
///   any other active user only the hosts they own.
/// * `node_id` - The branch node to revoke.
///
/// # Returns
///
/// `{credential}` with `revoked_at` set; revoking twice keeps the first
/// time.
///
/// # Errors
///
/// Returns 404 when the node is unknown or not the caller's, 400 when the
/// node has no host credential, 403 for a disabled user, and an error
/// response when the write fails.
#[utoipa::path(
    delete,
    path = "/api/config/node-credentials/{node_id}",
    params(("node_id" = String, Path, description = "Node id.")),
    responses(
        (status = 200, description = "The host's credential was revoked.", body = NodeCredentialRevoked),
        (status = 400, description = "The host has no credential to revoke.", body = crate::http_error::ErrorMessage, example = json!({"error": "node 7d2b9e4c-1f3a-4b8d-9c6e-2a5f8b1d4e7c has no host credential to revoke"})),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session has no user account (the standard error body), or the user must enroll a second factor first (`mfa_enrollment_required`).", body = crate::http_error::ErrorJson, examples(
            ("no_user" = (summary = "The session has no user account.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
            ("mfa_enrollment_required" = (summary = "The user must enroll a second factor first.", value = json!({"error": "mfa_enrollment_required", "message": "This server requires a passkey or authenticator app. Set one up to continue, or log out and finish later.", "status": 403}))),
        )),
        (status = 404, description = "No such host, or not one the caller may see.", body = crate::http_error::ErrorMessage, example = json!({"error": "node 7d2b9e4c-1f3a-4b8d-9c6e-2a5f8b1d4e7c not found"})),
        (status = 500, description = "The library database could not be read or written.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn delete_node_credential(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    Path(node_id): Path<String>,
) -> Result<Json<NodeCredentialRevoked>, Response> {
    let library = state.library_snapshot().await;
    let credential = revoke_node_credential(&library, &actor(caller), node_id.trim())
        .await
        .map_err(events_error)?;
    Ok(Json(NodeCredentialRevoked {
        credential: credential_json(&credential),
    }))
}

/// JSON body after a branch was confirmed.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct BranchConfirmed {
    /// The branch, which may now run every patron's work.
    #[schema(example = "7d2b9e4c-1f3a-4b8d-9c6e-2a5f8b1d4e7c")]
    pub node_id: String,
}

/// `POST /api/config/branches/confirm`: trust a branch with every patron's
/// work, as its owner's role allows. A branch that joined while its owner
/// was a Member runs only that owner's work, even after they become an
/// Owner or Administrator, until it is confirmed here: by its owner with a
/// fresh second factor (`step_up`), or by the operator.
#[utoipa::path(
    post,
    path = "/api/config/branches/confirm",
    request_body = PostBranchConfirm,
    responses(
        (status = 200, description = "The branch is confirmed.", body = BranchConfirmed),
        (status = 400, description = "The node is not a branch of an active Owner or Administrator.", body = crate::http_error::ErrorMessage, example = json!({"error": "node 7d2b9e4c-1f3a-4b8d-9c6e-2a5f8b1d4e7c is not a branch of an active Owner or Administrator"})),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The branch is not the caller's, an Owner turned off inviting branches for this Administrator, the caller did not confirm (`step_up_required`, `step_up_failed`, or `step_up_unavailable` with no second factor set up), the session has no user account (the standard error body), or the user must enroll a second factor first (`mfa_enrollment_required`).", body = crate::http_error::ErrorAnswer, examples(
            ("not_owned" = (summary = "Another patron's branch, or an unknown one.", value = json!({"error": "node 7d2b9e4c-1f3a-4b8d-9c6e-2a5f8b1d4e7c is not owned by this user"}))),
            ("step_up_required" = (summary = "The caller sent no second factor.", value = json!({"error": "step_up_required", "detail": "confirm with your authenticator app or a passkey to let this branch join"}))),
            ("no_user" = (summary = "The session has no user account.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
            ("mfa_enrollment_required" = (summary = "The user must enroll a second factor first.", value = json!({"error": "mfa_enrollment_required", "message": "This server requires a passkey or authenticator app. Set one up to continue, or log out and finish later.", "status": 403}))),
        )),
        (status = 404, description = "The operator named an unknown node.", body = crate::http_error::ErrorMessage, example = json!({"error": "node 7d2b9e4c-1f3a-4b8d-9c6e-2a5f8b1d4e7c not found"})),
        (status = 429, description = "Too many wrong second factors; wait a few minutes.", body = crate::http_error::ErrorDetail, example = json!({"error": "step_up_locked", "detail": "too many wrong tries; wait a few minutes"})),
        (status = 500, description = "The library database could not be read or written.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
// A handler: its doc comment is the OpenAPI description, so the error
// answers are documented in `responses` rather than an `# Errors` section.
#[allow(clippy::missing_errors_doc)]
pub async fn post_branch_confirm(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    headers: HeaderMap,
    Json(body): Json<PostBranchConfirm>,
) -> Result<Json<BranchConfirmed>, Response> {
    let library = state.library_snapshot().await;
    let node_id = body.node_id.trim();
    // The time step of the authenticator code this used up.
    let mut used_code = None;
    let by = match caller {
        UserCaller::Operator => None,
        UserCaller::User { user_id } => {
            // Whose branch it is comes first, so a wrong id spends no code.
            verify_node_owner(&library, user_id, node_id)
                .await
                .map_err(events_error)?;
            may_invite_branches(&library, user_id).await?;
            let user = branch::consenting_user(&state, caller).await?;
            // A Member is asked for no second factor, so one promoted
            // between here and the write must not pass without it.
            if !user.role.is_privileged() {
                return Err(events_error(LibraryError::Invalid(format!(
                    "node {node_id} is not a branch of an active Owner or Administrator"
                ))));
            }
            used_code =
                branch::confirm_trusted_branch(&state, &headers, &user, body.step_up).await?;
            Some(user_id)
        }
    };
    let node = match confirm_branch(&library, node_id, by).await {
        Ok(node) => node,
        Err(err) => {
            // Confirming twice changes nothing: the same code may try again.
            if let Some((user_id, time_step)) = by.zip(used_code) {
                let auth = state.auth_snapshot().await;
                auth.release_code_step(user_id, time_step).await;
            }
            return Err(events_error(err));
        }
    };
    let _ = library
        .insert_security_audit_event(
            &by.map_or_else(|| "operator".to_string(), |id| format!("user:{id}")),
            "branch_confirmed",
            Some(&serde_json::json!({ "node_id": node.node_id }).to_string()),
        )
        .await;
    tracing::info!(node_id = %node.node_id, "a branch was confirmed for its owner's role");
    Ok(Json(BranchConfirmed {
        node_id: node.node_id,
    }))
}

/// Checks that an Owner has not turned off inviting branches for
/// `user_id`, an Administrator; their nodes keep running.
///
/// # Errors
///
/// Returns 403 when they have, and an error response when the switch cannot
/// be read.
async fn may_invite_branches(
    library: &bookclerk_library::LibraryStore,
    user_id: i64,
) -> Result<(), Response> {
    match bookclerk_control_plane::administrator_switch_allows(
        library,
        user_id,
        bookclerk_control_plane::AdminControl::InviteBranches,
    )
    .await
    {
        Ok(true) => Ok(()),
        Ok(false) => Err(events_error(bookclerk_library::LibraryError::Forbidden(
            "an Owner has turned off inviting branches for you".into(),
        ))),
        Err(err) => Err(events_error(err)),
    }
}

/// `PUT /api/config/branch-enrollment` body.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[doc(hidden)]
pub struct PutBranchEnrollment {
    /// Whether branch nodes may enroll into this library.
    #[schema(example = true)]
    enabled: bool,
}

/// `GET /api/config/branch-enrollment`: whether branch nodes may enroll.
///
/// # Returns
///
/// `{enabled, revision}`; `revision` is `null` while the default (enabled)
/// applies.
///
/// # Errors
///
/// Returns an error response when the switch cannot be read.
#[utoipa::path(
    get,
    path = "/api/config/branch-enrollment",
    responses(
        (status = 200, description = "Whether branch nodes may enroll.", body = BranchEnrollment),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session has no user account (the standard error body), or the user must enroll a second factor first (`mfa_enrollment_required`).", body = crate::http_error::ErrorJson, examples(
            ("no_user" = (summary = "The session has no user account.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
            ("mfa_enrollment_required" = (summary = "The user must enroll a second factor first.", value = json!({"error": "mfa_enrollment_required", "message": "This server requires a passkey or authenticator app. Set one up to continue, or log out and finish later.", "status": 403}))),
        )),
        (status = 500, description = "The library database could not be read.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn get_branch_enrollment(
    State(state): State<Arc<AppState>>,
) -> Result<Json<BranchEnrollment>, Response> {
    let library = state.library_snapshot().await;
    let settings = load_branch_enrollment(&library)
        .await
        .map_err(events_error)?;
    Ok(Json(BranchEnrollment {
        enabled: settings.body.enabled,
        revision: settings.revision,
    }))
}

/// `PUT /api/config/branch-enrollment`: turn branch enrollment on or off. The
/// operator may always; a user only while the stored role is an active
/// Owner.
///
/// # Arguments
///
/// * `caller` - Who is asking; a user's role is read from the database.
/// * `body` - The new switch value.
///
/// # Returns
///
/// `{enabled, revision}` as stored.
///
/// # Errors
///
/// Returns 403 when the caller is neither the operator nor an active Owner,
/// and an error response when the switch cannot be written.
#[utoipa::path(
    put,
    path = "/api/config/branch-enrollment",
    request_body = PutBranchEnrollment,
    responses(
        (status = 200, description = "The switch after the change.", body = BranchEnrollment),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The user is not an active Owner, the session has no user account (the standard error body), or the user must enroll a second factor first (`mfa_enrollment_required`).", body = crate::http_error::ErrorAnswer, examples(
            ("not_owner" = (summary = "The user is not an active Owner.", value = json!({"error": "user 7 is not an active owner"}))),
            ("no_user" = (summary = "The session has no user account.", value = json!({"error": "forbidden", "message": "You do not have access to this resource.", "status": 403}))),
            ("mfa_enrollment_required" = (summary = "The user must enroll a second factor first.", value = json!({"error": "mfa_enrollment_required", "message": "This server requires a passkey or authenticator app. Set one up to continue, or log out and finish later.", "status": 403}))),
        )),
        (status = 409, description = "The setting kept changing under the write; retry.", body = crate::http_error::ErrorMessage, example = json!({"error": "core.branch_enrollment kept changing; retry"})),
        (status = 500, description = "The library database could not be read or written.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn put_branch_enrollment(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    Json(body): Json<PutBranchEnrollment>,
) -> Result<Json<BranchEnrollment>, Response> {
    let library = state.library_snapshot().await;
    let config_actor = match caller {
        UserCaller::Operator => ConfigActor::Operator {
            id: "operator".into(),
        },
        UserCaller::User { user_id } => verify_library_owner(&library, user_id)
            .await
            .map_err(events_error)?,
    };
    let doc = set_branch_enrollment_enabled(&library, &config_actor, body.enabled)
        .await
        .map_err(events_error)?;
    Ok(Json(BranchEnrollment {
        enabled: doc.body.enabled,
        revision: Some(doc.revision),
    }))
}

/// Largest enroll request body.
const MAX_ENROLL_BODY_BYTES: usize = 16 * 1024;

/// JSON error answer for the enroll endpoint.
#[doc(hidden)]
pub fn enroll_error(status: StatusCode, error: &str) -> Response {
    (status, Json(crate::http_error::ErrorMessage::new(error))).into_response()
}

/// Decodes a base64url public key.
#[doc(hidden)]
pub fn decode_key(raw: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(raw.trim())
        .ok()
}

/// `POST /api/node/v1/enroll`: redeem an enrollment link. Answers
/// `{library_id, node_id, sig}`; 403 `transport_insecure` when the connection
/// fails the transport policy, 403 `enrollment_refused` for any link that
/// does not redeem.
#[utoipa::path(
    post,
    path = "/api/node/v1/enroll",
    request_body = bookclerk_node_proto::InviteEnrollRequest,
    responses(
        (status = 200, description = "The host is enrolled; its node credential.", body = bookclerk_node_proto::InviteEnrollAnswer),
        (status = 400, description = "The body is not an enroll request, or its keys are not base64url.", body = crate::http_error::ErrorMessage, examples(
            ("malformed" = (summary = "The body does not parse as an enroll request.", value = json!({"error": "invalid enroll request"}))),
            ("bad_keys" = (summary = "A public key is not base64url.", value = json!({"error": "sign_pk and box_pk must be base64url"}))),
        )),
        (status = 403, description = "The connection failed the transport policy (`transport_insecure`, with the check in `reason`), or the link does not redeem: unknown, used, expired, revoked, or enrollment is off (`enrollment_refused`).", body = crate::http_error::NodeRefusal, examples(
            ("transport_insecure" = (summary = "Plain HTTP from another machine.", value = json!({"error": "transport_insecure", "reason": "plain_http"}))),
            ("enrollment_refused" = (summary = "The link does not redeem.", value = json!({"error": "enrollment_refused"}))),
        )),
        (status = 404, description = "The node API is not mounted on this listener (`node_api_unmounted`).", body = crate::http_error::ErrorMessage, example = json!({"error": "node_api_unmounted"})),
        (status = 413, description = "The body is larger than 16 KiB.", body = crate::http_error::ErrorMessage, example = json!({"error": "request too large"})),
        (status = 415, description = "The request is not `application/json`.", body = crate::http_error::ErrorMessage, example = json!({"error": "expected application/json"})),
        (status = 503, description = "The enrollment could not be read or recorded; try again (`enrollment_unavailable`).", body = crate::http_error::ErrorMessage, example = json!({"error": "enrollment_unavailable"})),
    ),
)]
pub async fn post_enroll(State(state): State<Arc<AppState>>, request: Request) -> Response {
    let (mut parts, body) = request.into_parts();
    if let Err(refused) = check_transport(&state, &mut parts, "enroll").await {
        return refused;
    }
    let body = match read_json_body(&parts.headers, body, MAX_ENROLL_BODY_BYTES).await {
        Ok(body) => body,
        Err(refused) => return refused,
    };
    let Ok(body) = parse_invite_enroll(&body) else {
        return enroll_error(StatusCode::BAD_REQUEST, "invalid enroll request");
    };
    let (Some(sign_public_key), Some(box_public_key)) =
        (decode_key(&body.sign_pk), decode_key(&body.box_pk))
    else {
        return enroll_error(
            StatusCode::BAD_REQUEST,
            "sign_pk and box_pk must be base64url",
        );
    };
    let request = RedeemRequest {
        link_id: body.link_id.trim().to_string(),
        proof: RedeemProof::Invite { sig: body.sig },
        sign_public_key,
        box_public_key,
        software_version: body.software_version,
    };
    let library = state.library_snapshot().await;
    // Read first: without its key the library could not sign the answer to
    // a link it had already spent.
    let identity = match library_identity(&library).await {
        Ok(identity) => identity,
        Err(err) => return redeem_refusal(err),
    };
    match redeem_enrollment_link(&library, &request).await {
        Ok(enrolled) => {
            let sig = identity.sign_enroll_answer(&EnrollAnswerContext {
                library_id: &enrolled.library_id,
                node_id: &enrolled.node_id,
                sign_public_key: &request.sign_public_key,
                box_public_key: &request.box_public_key,
                connection: ConnectionType::Branch,
                bootstrap: None,
                accounts: None,
            });
            Json(InviteEnrollAnswer {
                library_id: enrolled.library_id,
                node_id: enrolled.node_id,
                sig,
            })
            .into_response()
        }
        Err(err) => redeem_refusal(err),
    }
}

/// The answer to a redeem that failed, for links and branch sign-ins alike:
/// one generic 403 `enrollment_refused` for anything that does
/// not redeem, 400 for malformed keys.
#[doc(hidden)]
pub fn redeem_refusal(err: LibraryError) -> Response {
    match err {
        LibraryError::Forbidden(_) => enroll_error(StatusCode::FORBIDDEN, "enrollment_refused"),
        LibraryError::Invalid(detail) => enroll_error(StatusCode::BAD_REQUEST, &detail),
        err => {
            tracing::warn!(error = %err, "node enroll failed");
            enroll_error(StatusCode::SERVICE_UNAVAILABLE, "enrollment_unavailable")
        }
    }
}

/// Reads a small JSON request body: 415 without `Content-Type:
/// application/json`, 413 past `limit` (without buffering more).
async fn read_json_body(
    headers: &HeaderMap,
    body: axum::body::Body,
    limit: usize,
) -> Result<axum::body::Bytes, Response> {
    if !branch::is_json(headers) {
        return Err(enroll_error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "expected application/json",
        ));
    }
    axum::body::to_bytes(body, limit)
        .await
        .map_err(|_| enroll_error(StatusCode::PAYLOAD_TOO_LARGE, "request too large"))
}
