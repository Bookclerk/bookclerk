//! Patron API for patron links: Settings → Account → Linked libraries on a
//! branch (`docs/adr/person-state.md`).
//!
//! The branch's link to a library keeps the state of one person in step:
//! the Owner who ran the join. Any other patron links their own account
//! on that library here, so their listening, wishes, follows and ratings
//! follow them too:
//!
//! - `GET /api/me/linked-libraries`: the libraries this branch joined and,
//!   for each, whether the signed-in patron's state follows them there.
//! - `POST /api/me/linked-libraries/start` `{library_id}`: reads the
//!   library again at the branch link's address (it must still be the
//!   library the branch joined, with the same pinned certificate), makes
//!   the PKCE verifier and `state`, keeps them in memory for
//!   [`PENDING_PATRON_TTL`], and answers the authorize URL with the scope
//!   [`bookclerk_node_proto::PERSON_SYNC_SCOPE`]. The redirect URI is this
//!   branch's own [`PATRON_CALLBACK_PATH`].
//! - `POST /api/me/linked-libraries/callback` `{code, state, error?}`: the
//!   browser came back. The daemon matches `state` to the patron's pending
//!   link, redeems the code with the verifier only it holds, seals the
//!   token, and starts the patron's reader
//!   ([`super::CardHolder::Patron`]).
//! - `POST /api/me/linked-libraries/unlink` `{library_id}`: ends the link
//!   at the library when it can be reached, then deletes the token and
//!   what crossed on the link, whatever the library answered.
//!
//! Every route is for a signed-in patron, about their own links only; the
//! operator session has no person and gets 403 `user_required`. When the
//! branch leaves a library, every patron link to it ends too
//! ([`retire_patron_links_of`]).

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use bookclerk_library::control_plane::{
    forget_patron_link, list_library_links, list_patron_links, load_library_link, load_patron_card,
    load_patron_link, patron_link_refusal, patron_links_of, sign_out_patron_link, PatronLink,
    PatronLinkState,
};
use bookclerk_library::{hash_token, LibraryStore};
use bookclerk_node_client::{
    authorize_patron_link, exchange_clerk_code, inspect_library, ClerkRedeem,
};
use bookclerk_node_proto::{is_clerk_name, PATRON_CALLBACK_PATH};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::api::{end_session_at_library, redeem_failed};
use crate::api::AppState;
use crate::auth::UserCaller;
use crate::library_link::join::{
    callback_origin, join_error, join_failed, refuse_other_library, Replacing,
};
use crate::node_api::branch::no_store;

/// How long a started link waits for the browser to come back.
pub const PENDING_PATRON_TTL: Duration = Duration::from_secs(600);

/// Most patron links pending at once; starting another drops the oldest.
pub(crate) const MAX_PENDING_PATRONS: usize = 32;

/// A patron link waiting for the browser to come back. Kept in memory
/// only: a restart forgets it, and the patron starts again.
struct PendingPatron {
    /// The patron who started it; only they may finish it.
    user_id: i64,
    /// The library's canonical origin.
    origin: String,
    /// The pin of the branch link, for a self-signed library.
    spki_pin: Option<String>,
    /// The library id.
    library_id: String,
    /// The library's name.
    library_name: String,
    /// The PKCE verifier.
    verifier: Zeroizing<String>,
    /// The redirect URI the authorize URL named.
    redirect_uri: String,
    /// The name this branch asked to be shown as.
    branch_name: String,
    /// When the link started.
    started: Instant,
}

/// Pending links by `hash_token` of their `state`; the raw value is not
/// kept.
static PENDING: LazyLock<std::sync::Mutex<HashMap<String, PendingPatron>>> =
    LazyLock::new(|| std::sync::Mutex::new(HashMap::new()));

/// Locks the pending links, dropping expired ones.
fn pending() -> std::sync::MutexGuard<'static, HashMap<String, PendingPatron>> {
    let mut pending = PENDING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    pending.retain(|_, link| link.started.elapsed() < PENDING_PATRON_TTL);
    pending
}

/// Keeps `link` under `state_hash`, dropping the oldest when full.
fn keep_pending(state_hash: String, link: PendingPatron) {
    let mut pending = pending();
    while pending.len() >= MAX_PENDING_PATRONS {
        let oldest = pending
            .iter()
            .min_by_key(|(_, link)| link.started)
            .map(|(hash, _)| hash.clone());
        match oldest {
            Some(hash) => {
                pending.remove(&hash);
            }
            None => break,
        }
    }
    pending.insert(state_hash, link);
}

/// The signed-in patron, or 403 `user_required` for the operator session.
fn patron(caller: UserCaller) -> Result<i64, Response> {
    match caller {
        UserCaller::User { user_id } => Ok(user_id),
        UserCaller::Operator => Err(join_error(
            StatusCode::FORBIDDEN,
            "user_required",
            "linked libraries belong to a patron: sign in with your account",
        )),
    }
}

/// What this branch calls a library: the host of its address.
fn library_label(origin: &str) -> String {
    crate::node_api::branch::library_name(origin)
}

/// Whether a patron's state follows them to one library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LinkedLibraryState {
    /// The patron linked their account there; their state follows them.
    Linked,
    /// The patron linked it once and the library ended it; link again.
    SignedOut,
    /// Not linked.
    NotLinked,
    /// The branch's own link binds the patron, so their state already
    /// follows them; there is nothing to link.
    ThisBranch,
}

/// One library this branch joined, as the patron's list shows it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct LinkedLibraryView {
    /// The library id.
    #[schema(example = "c1f2e3d4-5a6b-4c7d-8e9f-0a1b2c3d4e5f")]
    pub library_id: String,
    /// What this branch calls the library (the host of its address).
    #[schema(example = "books.example.com")]
    pub name: String,
    /// Whether the patron's state follows them there.
    pub state: LinkedLibraryState,
    /// The patron's display name on the library, once linked.
    #[schema(example = "Riley")]
    pub display_name: Option<String>,
    /// RFC 3339 time of the link, once linked.
    #[schema(example = "2026-12-14T09:02:41Z")]
    pub linked_at: Option<String>,
}

/// JSON body for `GET /api/me/linked-libraries`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct LinkedLibraries {
    /// The libraries this branch joined, by id.
    pub libraries: Vec<LinkedLibraryView>,
}

/// The view of `library_id` for `user_id`.
fn view(
    library_id: &str,
    origin: &str,
    bound_to: Option<i64>,
    user_id: i64,
    link: Option<&PatronLink>,
) -> LinkedLibraryView {
    let state = if bound_to == Some(user_id) {
        LinkedLibraryState::ThisBranch
    } else {
        match link.map(|link| link.state) {
            Some(PatronLinkState::Active) => LinkedLibraryState::Linked,
            Some(PatronLinkState::SignedOut) => LinkedLibraryState::SignedOut,
            None => LinkedLibraryState::NotLinked,
        }
    };
    let linked = state == LinkedLibraryState::Linked;
    LinkedLibraryView {
        library_id: library_id.to_string(),
        name: library_label(origin),
        state,
        display_name: link
            .filter(|_| linked)
            .and_then(|link| link.display_name.clone()),
        linked_at: link.filter(|_| linked).map(|link| link.created_at.clone()),
    }
}

/// `GET /api/me/linked-libraries`.
#[utoipa::path(
    get,
    path = "/api/me/linked-libraries",
    responses(
        (status = 200, description = "The libraries this branch joined, and whether the patron's own state follows them to each.", body = LinkedLibraries),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session has no patron (`user_required`).", body = crate::http_error::ErrorDetail, example = json!({"error": "user_required", "detail": "linked libraries belong to a patron: sign in with your account"})),
        (status = 500, description = "The library database could not be read.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn get_linked_libraries(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
) -> Response {
    let user_id = match patron(caller) {
        Ok(user_id) => user_id,
        Err(refused) => return refused,
    };
    let store = state.library_snapshot().await;
    let (branches, links) = match (
        list_library_links(&store).await,
        patron_links_of(&store, user_id).await,
    ) {
        (Ok(branches), Ok(links)) => (branches, links),
        (Err(err), _) | (_, Err(err)) => return crate::config_authority::events_error(err),
    };
    let libraries = branches
        .iter()
        .filter(|branch| branch.is_active())
        .map(|branch| {
            let link = links
                .iter()
                .find(|link| link.library_id == branch.parent_library_id);
            view(
                &branch.parent_library_id,
                &branch.owner_origin,
                branch.person_user_id,
                user_id,
                link,
            )
        })
        .collect();
    Json(LinkedLibraries { libraries }).into_response()
}

/// `POST /api/me/linked-libraries/start` body.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LinkStartBody {
    /// A library this branch joined.
    #[schema(example = "c1f2e3d4-5a6b-4c7d-8e9f-0a1b2c3d4e5f")]
    library_id: String,
}

/// JSON body for `POST /api/me/linked-libraries/start`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct LinkStarted {
    /// The library's sign-in URL to open in the browser.
    #[schema(
        example = "https://books.example.com/oidc/authorize?client_id=bookclerk-clerk&scope=person%3Async&…"
    )]
    pub authorize_url: String,
    /// Seconds the pending link stays valid.
    #[schema(example = 600)]
    pub expires_in_secs: u64,
}

/// The name this branch asks to be shown as on the library: the host of
/// its own address, cut to a clerk name's length.
async fn branch_name(state: &AppState) -> String {
    let origin = {
        let cfg = state.config.read().await;
        crate::origin::effective_origin_from_config(&cfg, None)
    };
    let name: String = library_label(&origin)
        .chars()
        .take(bookclerk_node_proto::MAX_CLERK_NAME_BYTES)
        .collect();
    if is_clerk_name(&name) {
        name
    } else {
        "Bookclerk branch".into()
    }
}

/// `POST /api/me/linked-libraries/start`.
#[utoipa::path(
    post,
    path = "/api/me/linked-libraries/start",
    request_body = LinkStartBody,
    responses(
        (status = 200, description = "The library's sign-in URL to open.", body = LinkStarted),
        (status = 400, description = "This branch's address cannot take the library's answer (`invalid_address`).", body = crate::http_error::ErrorDetail, example = json!({"error": "invalid_address", "detail": "this install's address must be loopback or https to sign in"})),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session has no patron (`user_required`).", body = crate::http_error::ErrorDetail, example = json!({"error": "user_required", "detail": "linked libraries belong to a patron: sign in with your account"})),
        (status = 409, description = "This branch is not joined to that library, its own link already keeps the patron's state in step, or the patron is not active (`not_linkable`); the patron's link to it is still active (`already_linked`); or the library's address now answers for another library or with another certificate (`origin_mismatch`, `fingerprint_unconfirmed`).", body = crate::http_error::ErrorDetail, example = json!({"error": "not_linkable", "detail": "this branch is not joined to that library"})),
        (status = 502, description = "The library could not be reached (`unreachable`), or answered with an error (`library_error`).", body = crate::http_error::ErrorDetail, example = json!({"error": "unreachable", "detail": "owner unreachable: Connection refused (os error 111)"})),
        (status = 500, description = "The library database could not be read.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn post_linked_library_start(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    headers: HeaderMap,
    Json(body): Json<LinkStartBody>,
) -> Response {
    let user_id = match patron(caller) {
        Ok(user_id) => user_id,
        Err(refused) => return refused,
    };
    let store = state.library_snapshot().await;
    let library_id = body.library_id.trim();
    match patron_link_refusal(&store, library_id, user_id).await {
        Ok(None) => {}
        Ok(Some(refusal)) => return join_error(StatusCode::CONFLICT, "not_linkable", refusal),
        Err(err) => return crate::config_authority::events_error(err),
    }
    // A live link is unlinked first, so its reader and its session at the
    // library end with it.
    match load_patron_link(&store, library_id, user_id).await {
        Ok(Some(linked)) if linked.is_active() => {
            return join_error(
                StatusCode::CONFLICT,
                "already_linked",
                "your account is already linked to that library: unlink it first",
            )
        }
        Ok(_) => {}
        Err(err) => return crate::config_authority::events_error(err),
    }
    let branch = match load_library_link(&store, library_id).await {
        Ok(Some(branch)) => branch,
        Ok(None) => {
            return join_error(
                StatusCode::CONFLICT,
                "not_linkable",
                "this branch is not joined to that library",
            )
        }
        Err(err) => return crate::config_authority::events_error(err),
    };
    // Read the library again at the branch's address: it must still be
    // the library the branch joined, behind the certificate pinned then.
    let library = match inspect_library(&branch.owner_origin).await {
        Ok(library) => library,
        Err(err) => return join_failed(&err),
    };
    if let Some(refused) = refuse_other_library(
        &library,
        &branch.parent_library_id,
        branch.spki_pin.as_deref(),
        Replacing::PatronLink,
    ) {
        return refused;
    }
    let redirect_uri = {
        let cfg = state.config.read().await;
        format!(
            "{}{PATRON_CALLBACK_PATH}",
            callback_origin(&cfg, &headers).trim_end_matches('/')
        )
    };
    let name = branch_name(&state).await;
    let authorization = match authorize_patron_link(&library, &redirect_uri, &name) {
        Ok(authorization) => authorization,
        Err(err) => return join_failed(&err),
    };
    keep_pending(
        hash_token(&authorization.state),
        PendingPatron {
            user_id,
            origin: library.origin.clone(),
            spki_pin: library.spki_pin.clone(),
            library_id: library.info.library_id.clone(),
            library_name: library.info.library_name.clone(),
            verifier: authorization.verifier,
            redirect_uri: authorization.redirect_uri,
            branch_name: authorization.clerk_name,
            started: Instant::now(),
        },
    );
    tracing::info!(library_id = %library.info.library_id, user_id, "patron link started");
    no_store(
        Json(LinkStarted {
            authorize_url: authorization.authorize_url,
            expires_in_secs: PENDING_PATRON_TTL.as_secs(),
        })
        .into_response(),
    )
}

/// `POST /api/me/linked-libraries/callback` body.
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LinkCallbackBody {
    /// The code from the library.
    #[serde(default)]
    #[schema(example = "BhD5jGe21A8WEIm7SrdBZ-KXhs5B9HkeUSEc58grX94")]
    code: String,
    /// The `state` it came back with.
    #[serde(default)]
    #[schema(example = "c3RhdGUtOGY2ZTJkMWE")]
    state: String,
    /// The library's `error` (`access_denied`), when it sent one.
    #[serde(default)]
    #[schema(example = "access_denied")]
    error: Option<String>,
}

/// `POST /api/me/linked-libraries/callback`: redeems the library's code
/// with the link's verifier, seals the token and starts keeping the
/// patron's state in step. The pending link is ended whatever the outcome.
#[utoipa::path(
    post,
    path = "/api/me/linked-libraries/callback",
    request_body = LinkCallbackBody,
    responses(
        (status = 200, description = "The patron's state follows them to the library now.", body = LinkedLibraryView),
        (status = 400, description = "The callback carries no code (`invalid_request`).", body = crate::http_error::ErrorDetail, example = json!({"error": "invalid_request", "detail": "no code"})),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The library's user did not approve (`denied`), the library refused the code (`refused`), or the session has no patron (`user_required`).", body = crate::http_error::ErrorDetail, examples(
            ("denied" = (summary = "The library's user did not approve.", value = json!({"error": "denied", "detail": "the library's user did not link their account"}))),
            ("refused" = (summary = "The library refused the code.", value = json!({"error": "refused", "detail": "the library refused the sign-in: it was already used or took too long; start again"}))),
        )),
        (status = 410, description = "The link is unknown, already used, another patron's, or older than ten minutes; start again (`join_expired`).", body = crate::http_error::ErrorDetail, example = json!({"error": "join_expired", "detail": "this link is unknown, already used, or took longer than 10 minutes; start again"})),
        (status = 500, description = "The link stopped before it finished (`sign_in_failed`).", body = crate::http_error::ErrorDetail, example = json!({"error": "sign_in_failed", "detail": "the link stopped before it finished; check your linked libraries"})),
        (status = 502, description = "The library could not be reached (`unreachable`), answered with an error (`library_error`), its answer did not parse (`join_failed`), or the link could not be saved here (`join_unsaved`).", body = crate::http_error::ErrorDetail, example = json!({"error": "unreachable", "detail": "owner unreachable: Connection refused (os error 111)"})),
    ),
)]
pub async fn post_linked_library_callback(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    Json(body): Json<LinkCallbackBody>,
) -> Response {
    let user_id = match patron(caller) {
        Ok(user_id) => user_id,
        Err(refused) => return refused,
    };
    let code = Zeroizing::new(body.code);
    let state_hash = hash_token(body.state.trim());
    let link = {
        let mut pending = pending();
        // Only the patron who started a link finishes it; another's is
        // left for them.
        match pending.get(&state_hash) {
            Some(link) if link.user_id == user_id => pending.remove(&state_hash),
            _ => None,
        }
    };
    let Some(link) = link else {
        return join_error(
            StatusCode::GONE,
            "join_expired",
            "this link is unknown, already used, or took longer than 10 minutes; start again",
        );
    };
    if body.error.is_some() {
        return join_error(
            StatusCode::FORBIDDEN,
            "denied",
            "the library's user did not link their account",
        );
    }
    if code.trim().is_empty() {
        return join_error(StatusCode::BAD_REQUEST, "invalid_request", "no code");
    }
    let exchanged = exchange_clerk_code(&ClerkRedeem {
        origin: &link.origin,
        spki_pin: link.spki_pin.as_deref(),
        library_id: &link.library_id,
        library_name: &link.library_name,
        code: code.trim(),
        verifier: &link.verifier,
        redirect_uri: &link.redirect_uri,
        clerk_name: &link.branch_name,
    })
    .await;
    let exchanged = match exchanged {
        Ok(exchanged) => exchanged,
        Err(err) => return redeem_failed(&err),
    };
    // Recorded on its own task, so a request cut short still keeps the
    // token the library has handed over.
    let pending = PendingEnd {
        library_id: link.library_id.clone(),
        origin: link.origin.clone(),
        spki_pin: link.spki_pin.clone(),
    };
    let finished = bookclerk_config::task::spawn(async move {
        let link = pending;
        let store = state.library_snapshot().await;
        let recorded = exchanged.record_patron(&store, user_id).await;
        let branch = load_library_link(&store, &link.library_id)
            .await
            .ok()
            .flatten();
        if recorded.is_err() {
            // The library made a session this branch will never use: end
            // it rather than leave it in the patron's list there.
            let ended = end_session_at_library(
                &link.library_id,
                &link.origin,
                link.spki_pin.as_deref(),
                exchanged.card(),
            )
            .await;
            tracing::info!(library_id = %link.library_id, ended, "ended an unrecorded patron link at the library");
        }
        (recorded, branch)
    });
    let Ok((recorded, branch)) = finished.await else {
        return join_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "sign_in_failed",
            "the link stopped before it finished; check your linked libraries",
        );
    };
    match recorded {
        Ok(recorded) => {
            super::notify_clerk_links_changed();
            crate::live::poke(bookclerk_library::control_plane::LiveTopic::Libraries);
            let origin = branch
                .as_ref()
                .map_or(link.origin.as_str(), |branch| branch.owner_origin.as_str());
            let bound_to = branch.as_ref().and_then(|branch| branch.person_user_id);
            Json(view(
                &recorded.library_id,
                origin,
                bound_to,
                user_id,
                Some(&recorded),
            ))
            .into_response()
        }
        Err(err) => redeem_failed(&err),
    }
}

/// Where to end a redeemed link's session at the library when it cannot be
/// recorded here.
struct PendingEnd {
    /// The library id.
    library_id: String,
    /// The library's canonical origin.
    origin: String,
    /// The pin of the branch link, for a self-signed library.
    spki_pin: Option<String>,
}

/// `POST /api/me/linked-libraries/unlink` body.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UnlinkBody {
    /// The library to unlink.
    #[schema(example = "c1f2e3d4-5a6b-4c7d-8e9f-0a1b2c3d4e5f")]
    library_id: String,
}

/// JSON body for `POST /api/me/linked-libraries/unlink`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct Unlinked {
    /// The library unlinked.
    #[schema(example = "c1f2e3d4-5a6b-4c7d-8e9f-0a1b2c3d4e5f")]
    pub library_id: String,
    /// Whether the library ended the link's session too. False when it
    /// could not be reached: the session then stays in the patron's
    /// session list there until it idles out or they sign it out.
    #[schema(example = true)]
    pub library_signed_out: bool,
}

/// Ends `link` at the library when it can be reached (at the address of
/// this branch's link to it, joined or left), then deletes its token, what
/// crossed on it, and its row here whatever the library answered, and
/// tells the readers and the web app.
///
/// # Returns
///
/// Whether the library ended the link's session too.
///
/// # Errors
///
/// The write error; the link is then still listed here.
pub(crate) async fn retire_patron_link(
    store: &LibraryStore,
    link: &PatronLink,
) -> bookclerk_library::Result<bool> {
    let mut library_signed_out = false;
    if link.is_active() {
        let branch = load_library_link(store, &link.library_id).await?;
        match (branch, load_patron_card(store, link).await) {
            (Some(branch), Ok(card)) => {
                library_signed_out = end_session_at_library(
                    &link.library_id,
                    &branch.owner_origin,
                    branch.spki_pin.as_deref(),
                    &card,
                )
                .await;
            }
            (None, _) => {}
            (_, Err(err)) => {
                tracing::warn!(library_id = %link.library_id, error = %err, "could not read a patron link's token to end it at the library");
            }
        }
    }
    sign_out_patron_link(store, &link.library_id, link.user_id).await?;
    forget_patron_link(store, &link.library_id, link.user_id).await?;
    super::notify_clerk_links_changed();
    crate::live::poke(bookclerk_library::control_plane::LiveTopic::Libraries);
    Ok(library_signed_out)
}

/// Ends every patron link to `library_id`, for a branch that left it or
/// that the library revoked. A failure is logged; the reader of a link
/// whose branch link is gone ends it on its next dial.
pub(crate) async fn retire_patron_links_of(store: &LibraryStore, library_id: &str) {
    let links = match list_patron_links(store).await {
        Ok(links) => links,
        Err(err) => {
            tracing::warn!(%library_id, error = %err, "could not read the patron links of a departed library");
            return;
        }
    };
    for link in links.iter().filter(|link| link.library_id == library_id) {
        if let Err(err) = retire_patron_link(store, link).await {
            tracing::warn!(%library_id, user_id = link.user_id, error = %err, "could not end a patron link to a departed library");
        }
    }
}

/// `POST /api/me/linked-libraries/unlink`: ends the patron's link at the
/// library when it can be reached, then deletes the token and what crossed
/// on it here whatever the library answered.
#[utoipa::path(
    post,
    path = "/api/me/linked-libraries/unlink",
    request_body = UnlinkBody,
    responses(
        (status = 200, description = "The link and what crossed on it are gone here; `library_signed_out` says whether the library ended its session too.", body = Unlinked),
        (status = 401, description = "The caller is not signed in."),
        (status = 403, description = "The session has no patron (`user_required`).", body = crate::http_error::ErrorDetail, example = json!({"error": "user_required", "detail": "linked libraries belong to a patron: sign in with your account"})),
        (status = 404, description = "The patron has no link to that library (`not_found`).", body = crate::http_error::ErrorDetail, example = json!({"error": "not_found", "detail": "no such linked library"})),
        (status = 500, description = "The library database could not be written.", body = crate::http_error::ErrorMessage, example = json!({"error": "ORM / database plugin error: Connection Error: pool timed out while waiting for an open connection"})),
    ),
)]
pub async fn post_linked_library_unlink(
    State(state): State<Arc<AppState>>,
    Extension(caller): Extension<UserCaller>,
    Json(body): Json<UnlinkBody>,
) -> Response {
    let user_id = match patron(caller) {
        Ok(user_id) => user_id,
        Err(refused) => return refused,
    };
    let store = state.library_snapshot().await;
    let library_id = body.library_id.trim();
    let link = match load_patron_link(&store, library_id, user_id).await {
        Ok(Some(link)) => link,
        Ok(None) => {
            return join_error(StatusCode::NOT_FOUND, "not_found", "no such linked library")
        }
        Err(err) => return crate::config_authority::events_error(err),
    };
    match retire_patron_link(&store, &link).await {
        Ok(library_signed_out) => {
            tracing::info!(%library_id, user_id, library_signed_out, "a patron unlinked a library");
            Json(Unlinked {
                library_id: library_id.to_string(),
                library_signed_out,
            })
            .into_response()
        }
        Err(err) => crate::config_authority::events_error(err),
    }
}
