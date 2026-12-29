//! Connected services: the outside accounts a patron linked to themselves
//! for a plugin, and what plugins lately changed for them.
//!
//! A plugin that serves people elsewhere, such as a chat bot, asks for a
//! one-time address (`env.PATRONS.linkUrl`) and hands it to the person. The
//! address opens the web app's consent page with its token in the fragment;
//! the page reads what is asked and confirms it here, as the signed-in
//! patron. From then on the plugin acts for the patron when that outside
//! account asks it to, within the scopes an Administrator approved.
//!
//! The token travels only in request bodies, so no log or history of the
//! server or a proxy holds it.
//!
//! A plugin can also take link codes (`docs/adr/plugin-link-codes.md`): the
//! patron reads a code here and types it where the plugin serves them. An
//! Administrator makes the library's code the same way, for what the plugin
//! serves to everyone.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::Json;
use bookclerk_library::{
    LibraryError, LibraryStore, LinkCodePlugin, LinkCodeRequest, LinkCodeText, NewLinkCode,
    PatronLinkBody, PatronLinkRemoval, PatronLinkToken, PluginChangeKind, LINK_CODE_SPACING_MS,
};
use bookclerkd_core::plugin_names::PluginNames;
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::auth::CallerRefusal;
use crate::http_error::ErrorMessage;
use crate::profile::require_self_user_id;

/// A refused or failed call: a status with an [`ErrorMessage`].
type ApiError = axum::response::ErrorResponse;

/// Most links one answer lists.
const MAX_LINKS: u64 = 200;

/// Most changes one answer lists.
const MAX_CHANGES: u64 = 100;

/// The answer to a session that is not a patron's own.
const NOT_A_PATRON: &str = "connected services belong to a patron: sign in with your account";

/// An error answer.
fn refuse(status: StatusCode, message: &str) -> ApiError {
    (status, Json(ErrorMessage::new(message))).into()
}

/// The answer to a library failure, whose cause is only logged.
fn failed(route: &str, err: &LibraryError) -> ApiError {
    tracing::error!(error = %err, route, "connected services call failed");
    refuse(
        StatusCode::INTERNAL_SERVER_ERROR,
        "the library could not be read or changed",
    )
}

/// The patron behind the session, who acts for themselves.
///
/// An operator who acts as a patron is refused: a link outlives that session,
/// so it would let the operator's own outside account go on as the patron.
///
/// # Errors
///
/// `403` for a session with no patron of its own, `503` when the session
/// could not be checked.
async fn patron(state: &AppState, headers: &HeaderMap) -> Result<i64, ApiError> {
    match require_self_user_id(state, headers).await {
        Ok(user_id) => Ok(user_id),
        // The route's own check let the caller in, so somebody is signed in.
        Err(CallerRefusal::Status(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)) => {
            Err(refuse(StatusCode::FORBIDDEN, NOT_A_PATRON))
        }
        Err(refusal) => Err(refusal.into()),
    }
}

/// An outside account linked to the caller.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ConnectedAccount {
    /// Provenance-qualified key of the plugin that uses the link.
    #[schema(example = "platform:bookclerk/discord-bot")]
    plugin_key: String,
    /// The plugin's name.
    #[schema(example = "Discord bot")]
    plugin_name: String,
    /// The outside account's own id, sent back to remove the link.
    #[schema(example = "80351110224678912")]
    external_id: String,
    /// How the plugin named the outside account.
    #[schema(example = "@riley on Discord")]
    label: String,
    /// When the patron confirmed the link (RFC 3339).
    #[schema(example = "2026-12-23T18:04:05+00:00")]
    linked_at: String,
}

/// What a plugin changed for the caller; the same change made again counts
/// on one entry.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PluginChangeView {
    /// Provenance-qualified key of the plugin.
    #[schema(example = "platform:bookclerk/discord-bot")]
    plugin_key: String,
    /// The plugin's name.
    #[schema(example = "Discord bot")]
    plugin_name: String,
    /// What it did.
    #[schema(example = "add_wish")]
    kind: PluginChangeKind,
    /// The book, series or person it did it to, as named then.
    #[schema(example = "Leviathan Wakes")]
    title: String,
    /// How often it did so.
    #[schema(example = 1)]
    changes: i64,
    /// When it last did (RFC 3339).
    #[schema(example = "2026-12-23T18:04:05+00:00")]
    changed_at: String,
}

/// A plugin that takes link codes now.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct LinkCodeOffer {
    /// Provenance-qualified key of the plugin, sent back to make a code.
    #[schema(example = "platform:bookclerk/discord-bot")]
    plugin_key: String,
    /// The plugin's name.
    #[schema(example = "Discord bot")]
    plugin_name: String,
    /// What a code connects, in the plugin's words.
    #[schema(example = "Discord")]
    name: String,
    /// Where to type the code, in the plugin's words.
    #[schema(example = "In Discord, type /link and the code.")]
    hint: String,
}

impl LinkCodeOffer {
    /// The offer `text` of `plugin`, whose name is looked up in `names`.
    fn new(plugin_key: String, text: LinkCodeText, names: &PluginNames) -> Self {
        Self {
            plugin_name: names.name_of(&plugin_key),
            plugin_key,
            name: text.name,
            hint: text.hint,
        }
    }
}

/// `GET /api/me/connected-services` answer.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct ConnectedServices {
    /// Plugins the caller can link an outside account for by a code, by
    /// their keys.
    offers: Vec<LinkCodeOffer>,
    /// Linked outside accounts, newest first.
    accounts: Vec<ConnectedAccount>,
    /// What plugins changed for the caller in the last 90 days, newest
    /// first, at most 100.
    changes: Vec<PluginChangeView>,
}

/// Lists the outside accounts linked to the caller, the plugins they can
/// link one for by a code, and what plugins lately changed for them.
///
/// Access: any signed-in library user, for themselves; not an operator
/// acting as one.
#[utoipa::path(
    get,
    path = "/api/me/connected-services",
    security(("portalSession" = []), ("operatorSession" = [])),
    responses(
        (status = 200, description = "The caller's links and recent changes.", body = ConnectedServices),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The session is not a library user's own: an operator, or an operator acting as one.", body = ErrorMessage, example = json!({"error": NOT_A_PATRON})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read or changed"})),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn get_connected_services(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<ConnectedServices>, ApiError> {
    const ROUTE: &str = "GET /api/me/connected-services";
    let user_id = patron(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let links = library
        .patron_links_of(user_id, MAX_LINKS)
        .await
        .map_err(|err| failed(ROUTE, &err))?;
    let changes = library
        .plugin_changes_for(user_id, MAX_CHANGES)
        .await
        .map_err(|err| failed(ROUTE, &err))?;
    let offered: Vec<_> = library
        .link_code_plugins()
        .await
        .map_err(|err| failed(ROUTE, &err))?
        .into_iter()
        .filter_map(|plugin| Some((plugin.plugin_key, plugin.patron?)))
        .collect();
    // Most patrons have none of them; reading every package can wait for one.
    let names = if links.is_empty() && changes.is_empty() && offered.is_empty() {
        PluginNames::default()
    } else {
        PluginNames::load(&state, &library).await
    };
    Ok(Json(ConnectedServices {
        offers: offered
            .into_iter()
            .map(|(plugin_key, text)| LinkCodeOffer::new(plugin_key, text, &names))
            .collect(),
        accounts: links
            .into_iter()
            .map(|link| ConnectedAccount {
                plugin_name: names.name_of(&link.plugin_key),
                plugin_key: link.plugin_key,
                external_id: link.external_id,
                label: link.label,
                linked_at: link.created_at,
            })
            .collect(),
        changes: changes
            .into_iter()
            .map(|change| PluginChangeView {
                plugin_name: names.name_of(&change.plugin_key),
                plugin_key: change.plugin_key,
                kind: change.kind,
                title: change.title,
                changes: change.changes,
                changed_at: change.changed_at,
            })
            .collect(),
    }))
}

/// The token of a link address, from the page's fragment.
#[derive(Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)] // Documents the body; the routes read `PatronLinkBody`.
pub struct LinkTokenBody {
    /// What follows `#` in the address.
    #[schema(example = "u3Jx0m5vQkq2n8Zr4Wc7Yb1Td6Hf9Lg0Ps5Va2Ne8Ko")]
    token: String,
}

/// What a link address asks the caller to confirm.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct PendingLinkView {
    /// Provenance-qualified key of the plugin that asks.
    #[schema(example = "platform:bookclerk/discord-bot")]
    plugin_key: String,
    /// The plugin's name.
    #[schema(example = "Discord bot")]
    plugin_name: String,
    /// How the plugin names the outside account.
    #[schema(example = "@riley on Discord")]
    label: String,
    /// The signed-in patron the account would be linked to.
    #[schema(example = "Riley")]
    display_name: Option<String>,
}

/// The answer to a token that asks for nothing (anymore).
const NOT_WAITING: &str = "this address was used, has expired, or was replaced by a newer one";

/// The token in `body`.
///
/// # Errors
///
/// `404` for one no address has, as for one that no longer works.
fn link_token(body: &PatronLinkBody) -> Result<PatronLinkToken, ApiError> {
    body.token()
        .ok_or_else(|| refuse(StatusCode::NOT_FOUND, NOT_WAITING))
}

/// Reads what a link address asks for, without confirming it.
///
/// Access: any signed-in library user, for themselves; not an operator
/// acting as one.
#[utoipa::path(
    post,
    path = "/api/me/connected-services/pending",
    security(("portalSession" = []), ("operatorSession" = [])),
    request_body = LinkTokenBody,
    responses(
        (status = 200, description = "What is asked, and of whom.", body = PendingLinkView),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The session is not a library user's own: an operator, or an operator acting as one.", body = ErrorMessage, example = json!({"error": NOT_A_PATRON})),
        (status = 404, description = "The address asks for nothing (anymore).", body = ErrorMessage, example = json!({"error": NOT_WAITING})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read or changed"})),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn post_pending_link(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<PatronLinkBody>,
) -> Result<Json<PendingLinkView>, ApiError> {
    const ROUTE: &str = "POST /api/me/connected-services/pending";
    let user_id = patron(&state, &headers).await?;
    let token = link_token(&body)?;
    let library = state.library_snapshot().await;
    let pending = library
        .pending_patron_link(&token)
        .await
        .map_err(|err| failed(ROUTE, &err))?
        .ok_or_else(|| refuse(StatusCode::NOT_FOUND, NOT_WAITING))?;
    let user = library
        .get_user(user_id)
        .await
        .map_err(|err| failed(ROUTE, &err))?;
    Ok(Json(PendingLinkView {
        plugin_name: PluginNames::load(&state, &library)
            .await
            .name_of(&pending.plugin_key),
        plugin_key: pending.plugin_key,
        label: pending.label,
        display_name: user.and_then(|user| user.display_name),
    }))
}

/// Links the outside account of a link address to the caller. The address
/// works once; an account linked to someone else before moves to the caller.
///
/// Access: any signed-in library user, for themselves; not an operator
/// acting as one.
#[utoipa::path(
    post,
    path = "/api/me/connected-services/confirm",
    security(("portalSession" = []), ("operatorSession" = [])),
    request_body = LinkTokenBody,
    responses(
        (status = 204, description = "The account is linked to the caller."),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The session is not a library user's own: an operator, or an operator acting as one.", body = ErrorMessage, example = json!({"error": NOT_A_PATRON})),
        (status = 404, description = "The address asks for nothing (anymore).", body = ErrorMessage, example = json!({"error": NOT_WAITING})),
        (status = 500, description = "The library could not be written.", body = ErrorMessage, example = json!({"error": "the library could not be read or changed"})),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn post_confirm_link(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<PatronLinkBody>,
) -> Result<StatusCode, ApiError> {
    let user_id = patron(&state, &headers).await?;
    let token = link_token(&body)?;
    let linked = state
        .library_snapshot()
        .await
        .confirm_patron_link(&token, user_id)
        .await
        .map_err(|err| failed("POST /api/me/connected-services/confirm", &err))?;
    if linked {
        tracing::info!(user_id, "a patron connected an outside account");
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(refuse(StatusCode::NOT_FOUND, NOT_WAITING))
    }
}

/// The answer to a link the caller does not have.
fn no_such_account() -> ApiError {
    refuse(StatusCode::NOT_FOUND, "no such connected account")
}

/// Which link to remove.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)] // Documents the body; the route reads `PatronLinkRemoval`.
pub struct RemoveLinkBody {
    /// The plugin's key, as listed.
    #[schema(example = "platform:bookclerk/discord-bot")]
    plugin_key: String,
    /// The outside account's id, as listed.
    #[schema(example = "80351110224678912")]
    external_id: String,
}

/// Removes one of the caller's links: the plugin no longer knows who that
/// outside account is. What it changed before stays.
///
/// Access: any signed-in library user, for themselves; not an operator
/// acting as one.
#[utoipa::path(
    post,
    path = "/api/me/connected-services/remove",
    security(("portalSession" = []), ("operatorSession" = [])),
    request_body = RemoveLinkBody,
    responses(
        (status = 204, description = "The link is gone."),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The session is not a library user's own: an operator, or an operator acting as one.", body = ErrorMessage, example = json!({"error": NOT_A_PATRON})),
        (status = 404, description = "The caller has no such link.", body = ErrorMessage, example = json!({"error": "no such connected account"})),
        (status = 500, description = "The library could not be written.", body = ErrorMessage, example = json!({"error": "the library could not be read or changed"})),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn post_remove_link(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<PatronLinkRemoval>,
) -> Result<StatusCode, ApiError> {
    let user_id = patron(&state, &headers).await?;
    let (plugin_key, external_id) = body.link().ok_or_else(no_such_account)?;
    let removed = state
        .library_snapshot()
        .await
        .remove_patron_link(plugin_key, external_id, Some(user_id))
        .await
        .map_err(|err| failed("POST /api/me/connected-services/remove", &err))?;
    if removed {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(no_such_account())
    }
}

/// Which plugin a code is for.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)] // Documents the body; the routes read `LinkCodeRequest`.
pub struct LinkCodeBody {
    /// The plugin's key, as listed.
    #[schema(example = "platform:bookclerk/discord-bot")]
    plugin_key: String,
}

/// A link code just made.
#[derive(Serialize, utoipa::ToSchema)]
pub struct LinkCodeView {
    /// The code. Whoever types it first uses it, so it is shown to the
    /// person who asked and nowhere else.
    #[schema(example = "7K3M-9QXT")]
    code: String,
    /// When it stops working (RFC 3339): ten minutes after it was made, or
    /// once it is used or replaced.
    #[schema(example = "2026-12-23T18:14:05+00:00")]
    expires_at: String,
}

/// The answer to a plugin that takes no such code now.
const NO_CODES: &str = "this plugin takes no codes now";

/// The answer to a code asked for right after another.
const CODE_TOO_SOON: &str = "a code was made a moment ago; try again in a few seconds";

/// Makes a code for the plugin `body` names.
///
/// # Arguments
///
/// * `body` - The request.
/// * `user_id` - The patron the code is for; `None` for the library's.
/// * `route` - The route, for the log.
///
/// # Errors
///
/// `404` for a plugin that takes no such code now, `429` right after another
/// code, `500` when the library could not be read or written.
async fn make_code(
    library: &LibraryStore,
    body: &LinkCodeRequest,
    user_id: Option<i64>,
    route: &str,
) -> Result<Json<LinkCodeView>, ApiError> {
    let takes = |plugin: &LinkCodePlugin| {
        plugin.plugin_key == body.plugin_key()
            && if user_id.is_some() {
                plugin.patron.is_some()
            } else {
                plugin.library.is_some()
            }
    };
    let plugin = library
        .link_code_plugins()
        .await
        .map_err(|err| failed(route, &err))?
        .into_iter()
        .find(takes)
        .ok_or_else(|| refuse(StatusCode::NOT_FOUND, NO_CODES))?;
    let made = library
        .new_link_code(&plugin, user_id)
        .await
        .map_err(|err| failed(route, &err))?;
    let Some(NewLinkCode {
        shown,
        expires_at_ms,
    }) = made
    else {
        let wait = (LINK_CODE_SPACING_MS / 1000).to_string();
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            [(header::RETRY_AFTER, wait)],
            Json(ErrorMessage::new(CODE_TOO_SOON)),
        )
            .into());
    };
    Ok(Json(LinkCodeView {
        code: shown.as_str().to_owned(),
        expires_at: chrono::DateTime::from_timestamp_millis(expires_at_ms)
            .unwrap_or_default()
            .to_rfc3339(),
    }))
}

/// Makes a code that links an outside account to the caller: they type it
/// where the plugin serves them. It works once, for ten minutes, and ends
/// the caller's last one for the same plugin.
///
/// Access: any signed-in library user, for themselves; not an operator
/// acting as one.
#[utoipa::path(
    post,
    path = "/api/me/connected-services/code",
    security(("portalSession" = []), ("operatorSession" = [])),
    request_body = LinkCodeBody,
    responses(
        (status = 200, description = "The code.", body = LinkCodeView),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The session is not a library user's own: an operator, or an operator acting as one.", body = ErrorMessage, example = json!({"error": NOT_A_PATRON})),
        (status = 404, description = "The plugin takes no patron's code now.", body = ErrorMessage, example = json!({"error": NO_CODES})),
        (status = 429, description = "The last code was made moments ago; `Retry-After` says how many seconds to wait.", body = ErrorMessage, example = json!({"error": CODE_TOO_SOON})),
        (status = 500, description = "The library could not be read or written.", body = ErrorMessage, example = json!({"error": "the library could not be read or changed"})),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn post_link_code(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<LinkCodeRequest>,
) -> Result<Json<LinkCodeView>, ApiError> {
    let user_id = patron(&state, &headers).await?;
    let library = state.library_snapshot().await;
    make_code(
        &library,
        &body,
        Some(user_id),
        "POST /api/me/connected-services/code",
    )
    .await
}

/// `GET /api/plugins/link-codes` answer.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub struct LibraryLinkCodes {
    /// Plugins that take the library's code now, by their keys.
    offers: Vec<LinkCodeOffer>,
}

/// Lists the plugins that take a code from the library itself, to connect
/// what they serve to everyone, such as a chat server.
#[utoipa::path(
    get,
    path = "/api/plugins/link-codes",
    responses(
        (status = 200, description = "The plugins that take the library's code now.", body = LibraryLinkCodes),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read or changed"})),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn get_library_link_codes(
    State(state): State<Arc<AppState>>,
) -> Result<Json<LibraryLinkCodes>, ApiError> {
    let library = state.library_snapshot().await;
    let offered: Vec<_> = library
        .link_code_plugins()
        .await
        .map_err(|err| failed("GET /api/plugins/link-codes", &err))?
        .into_iter()
        .filter_map(|plugin| Some((plugin.plugin_key, plugin.library?)))
        .collect();
    let names = if offered.is_empty() {
        PluginNames::default()
    } else {
        PluginNames::load(&state, &library).await
    };
    Ok(Json(LibraryLinkCodes {
        offers: offered
            .into_iter()
            .map(|(plugin_key, text)| LinkCodeOffer::new(plugin_key, text, &names))
            .collect(),
    }))
}

/// Makes the library's code for a plugin. Whoever types it where the plugin
/// serves them connects that place to the library. It works once, for ten
/// minutes, and ends the library's last one for the same plugin.
#[utoipa::path(
    post,
    path = "/api/plugins/link-codes",
    request_body = LinkCodeBody,
    responses(
        (status = 200, description = "The code.", body = LinkCodeView),
        (status = 404, description = "The plugin takes no library's code now.", body = ErrorMessage, example = json!({"error": NO_CODES})),
        (status = 429, description = "The last code was made moments ago; `Retry-After` says how many seconds to wait.", body = ErrorMessage, example = json!({"error": CODE_TOO_SOON})),
        (status = 500, description = "The library could not be read or written.", body = ErrorMessage, example = json!({"error": "the library could not be read or changed"})),
    ),
)]
#[doc(hidden)]
#[allow(clippy::missing_errors_doc)] // Its doc comment is the route's OpenAPI description.
pub async fn post_library_link_code(
    State(state): State<Arc<AppState>>,
    Json(body): Json<LinkCodeRequest>,
) -> Result<Json<LinkCodeView>, ApiError> {
    let library = state.library_snapshot().await;
    let made = make_code(&library, &body, None, "POST /api/plugins/link-codes").await?;
    tracing::info!(
        plugin = body.plugin_key(),
        "a code to connect a plugin to the library was made"
    );
    Ok(made)
}
