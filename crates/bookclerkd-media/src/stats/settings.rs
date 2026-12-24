//! What a patron sets for their stats, and the library's shared goal.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use bookclerk_control_plane::{
    set_shared_listening_goal, verify_patron_administrator, AdminControl, ConfigActor,
};
use bookclerk_library::{
    LibraryError, ListeningGoal, ListeningSettings, SharedGoalBody, StatsSettingsBody,
};
use serde::Serialize;

use super::{refused, Reader};
use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::WorksError;

/// Error answer of the shared goal's route: a status and an `error`
/// message, or the session-check refusal.
type GoalError = axum::response::ErrorResponse;

/// What a patron set for their stats.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct StatsSettingsJson {
    /// IANA name of the zone their days are counted in when others see
    /// them; absent until a browser has reported one.
    #[schema(example = "Europe/Paris")]
    time_zone: Option<&'static str>,
    /// Their goal for the year.
    goal: Option<ListeningGoal>,
    /// Whether they answered the note that patrons see each other's
    /// listening.
    #[schema(example = true)]
    notice_seen: bool,
}

impl From<ListeningSettings> for StatsSettingsJson {
    fn from(settings: ListeningSettings) -> Self {
        Self {
            time_zone: settings.time_zone.map(bookclerk_library::StatsZone::name),
            goal: settings.goal,
            notice_seen: settings.notice_seen,
        }
    }
}

/// The library's shared goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct SharedGoalJson {
    /// Hours of listening in a calendar year; absent with no goal.
    #[schema(example = 500)]
    hours: Option<u32>,
}

/// Changes what the caller set for their stats: the zone their days are
/// counted in, their goal for the year, and whether they answered the note
/// about sharing. A field left out stays as it is.
#[utoipa::path(
    patch,
    path = "/api/stats/settings",
    request_body = StatsSettingsBody,
    responses(
        (status = 200, description = "The settings after the change.", body = StatsSettingsJson),
        (status = 400, description = "The zone does not exist, or the goal is out of range.", body = ErrorMessage, example = json!({"error": "a goal is from 1 to 8784"})),
        (status = 401, description = "The session ended since the request was admitted.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The caller is the operator, who has no listening.", body = ErrorMessage, example = json!({"error": "only a patron has listening of their own"})),
        (status = 415, description = "The request did not declare a JSON body.", body = String, content_type = "text/plain", example = json!("Expected request with `Content-Type: application/json`")),
        (status = 422, description = "The JSON does not fit the body.", body = String, content_type = "text/plain", example = json!("Failed to deserialize the JSON body into the target type: goal.kind: unknown variant `pages`, expected `books` or `hours` at line 1 column 23")),
        (status = 500, description = "The library could not be read or written.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn patch_stats_settings(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<StatsSettingsBody>,
) -> Result<Json<StatsSettingsJson>, WorksError> {
    const ROUTE: &str = "PATCH /api/stats/settings";
    // The same checks the fuzz target drives (`parse_stats_settings_request`).
    let edit = body.validate().map_err(|err| refused(ROUTE, &err))?;
    let library = state.library_snapshot().await;
    let user_id = Reader::of(&state, &library, &headers, ROUTE)
        .await?
        .patron()?;
    let settings = library
        .change_listening_settings(user_id, &edit)
        .await
        .map_err(|err| refused(ROUTE, &err))?;
    Ok(Json(settings.into()))
}

/// Sets how many hours the library's patrons aim to listen to together in
/// a calendar year, or clears it. Only the operator, an Owner, or an
/// Administrator whom an Owner lets set patron limits may call it.
#[utoipa::path(
    put,
    path = "/api/stats/goal",
    extensions(("x-bookclerk-access" = json!(crate::openapi::SWITCHED_ADMINISTRATORS_RULE))),
    request_body = SharedGoalBody,
    responses(
        (status = 200, description = "The goal after the change.", body = SharedGoalJson),
        (status = 400, description = "The goal is out of range.", body = ErrorMessage, example = json!({"error": "a shared goal is from 1 to 1000000 hours"})),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The caller is not an Administrator, or an Owner turned off setting patron limits for them.", body = ErrorMessage, example = json!({"error": "only an Administrator whom an Owner lets set patron limits can change the goal"})),
        (status = 409, description = "The goal kept changing underneath the write; retry.", body = ErrorMessage, example = json!({"error": "core.listening_goal kept changing; retry"})),
        (status = 415, description = "The request did not declare a JSON body.", body = String, content_type = "text/plain", example = json!("Expected request with `Content-Type: application/json`")),
        (status = 422, description = "The JSON does not fit the body.", body = String, content_type = "text/plain", example = json!("Failed to deserialize the JSON body into the target type: missing field `hours` at line 1 column 2")),
        (status = 500, description = "The goal could not be saved.", body = ErrorMessage, example = json!({"error": "the goal could not be saved"})),
    ),
)]
pub(crate) async fn put_shared_goal(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<SharedGoalBody>,
) -> Result<Json<SharedGoalJson>, GoalError> {
    let user_id = administrator(&state, &headers).await?;
    // The same checks the fuzz target drives (`parse_shared_goal_request`).
    let hours = body.validate().map_err(unsaved)?;
    let library = state.library_snapshot().await;
    let actor = match user_id {
        None => ConfigActor::Operator {
            id: "operator".into(),
        },
        Some(user_id) => verify_patron_administrator(&library, user_id)
            .await
            .map_err(unsaved)?,
    };
    if set_shared_listening_goal(&library, &actor, hours)
        .await
        .map_err(unsaved)?
    {
        let by = user_id.map_or_else(|| "operator".to_string(), |id| format!("user:{id}"));
        let detail = serde_json::json!({ "hours": hours }).to_string();
        let _ = library
            .insert_security_audit_event(&by, "listening_goal", Some(&detail))
            .await;
    }
    Ok(Json(SharedGoalJson { hours }))
}

/// The caller, refused unless they may set what applies to every patron.
///
/// # Errors
///
/// The refusal, as an answer.
pub(super) async fn administrator(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Option<i64>, GoalError> {
    crate::auth::library_administrator(state, headers, Some(AdminControl::SetPatronLimits))
        .await
        .map_err(|refusal| {
            refusal
                .answer(|status| {
                    let message = if status == StatusCode::UNAUTHORIZED {
                        "sign in first"
                    } else if status == StatusCode::INTERNAL_SERVER_ERROR {
                        "your permissions could not be read"
                    } else {
                        "only an Administrator whom an Owner lets set patron limits can change the goal"
                    };
                    (status, Json(ErrorMessage::new(message)))
                })
                .into()
        })
}

/// The answer for a goal the library refused or could not save.
fn unsaved(err: LibraryError) -> GoalError {
    let answer: WorksError = match err {
        LibraryError::Invalid(message) => {
            (StatusCode::BAD_REQUEST, Json(ErrorMessage::new(message)))
        }
        LibraryError::Conflict(message) => (StatusCode::CONFLICT, Json(ErrorMessage::new(message))),
        other => {
            tracing::error!(error = %other, "the shared listening goal could not be saved");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorMessage::new("the goal could not be saved")),
            )
        }
    };
    answer.into()
}
