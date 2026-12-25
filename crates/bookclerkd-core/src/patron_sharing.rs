//! The library-wide switch for what patrons may see of each other. Each
//! patron's own choice, and reading both, are beside the player and the
//! stats (`bookclerkd-media`), which show what is shared.

use std::sync::Arc;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::Json;
use bookclerk_control_plane::{
    change_patron_sharing, verify_patron_administrator, ConfigActor, PatchPatronSharing,
    PatronSharing,
};

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::patron_scopes::{library_error, may_set_limits, provisioner, ScopeError};

/// Changes what the library lets its patrons see of each other: with
/// `places` off, the player shows nobody where anybody else is in a book,
/// with `reviews` off a book's page shows nobody's review but the reader's
/// own, and with `stats` off the Stats page shows nobody anybody else's
/// listening, whatever each patron chose. A switch left out keeps its value.
#[utoipa::path(
    patch,
    path = "/api/sharing/library",
    request_body = PatchPatronSharing,
    security(("operatorToken" = []), ("operatorSession" = []), ("portalSession" = [])),
    responses(
        (status = 200, description = "The library's switches after the change.", body = PatronSharing),
        (status = 401, description = "The caller is not signed in.", body = ErrorMessage, example = json!({"error": "unauthorized"})),
        (status = 403, description = "The caller is not an Owner or Administrator, or an Owner has turned off setting patron limits for them.", body = ErrorMessage, example = json!({"error": "forbidden"})),
        (status = 409, description = "The switches kept changing underneath the write; retry.", body = ErrorMessage, example = json!({"error": "core.patron_sharing kept changing; retry"})),
        (status = 500, description = "The switches could not be written.", body = ErrorMessage, example = json!({"error": "the patron's scope or controls could not be read or written"})),
        (status = 503, description = "The sign-in could not be checked because the library did not answer in time (`session_check_unavailable`); ask again after `Retry-After` seconds."),
    ),
)]
pub(crate) async fn patch_library_sharing(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<PatchPatronSharing>,
) -> Result<Json<PatronSharing>, ScopeError> {
    const ROUTE: &str = "PATCH /api/sharing/library";
    let actor = provisioner(&state, &headers).await?;
    let library = state.library_snapshot().await;
    may_set_limits(&library, actor).await?;
    let config_actor = match actor.user_id() {
        None => ConfigActor::Operator {
            id: "operator".into(),
        },
        Some(user_id) => verify_patron_administrator(&library, user_id)
            .await
            .map_err(|err| library_error(ROUTE, err))?,
    };
    let sharing = change_patron_sharing(&library, &config_actor, body)
        .await
        .map_err(|err| library_error(ROUTE, err))?;
    let _ = library
        .insert_security_audit_event(
            &actor.audit_actor(),
            "patron_sharing",
            Some(&format!(
                r#"{{"places":{},"reviews":{},"stats":{}}}"#,
                sharing.places, sharing.reviews, sharing.stats
            )),
        )
        .await;
    Ok(Json(sharing))
}
