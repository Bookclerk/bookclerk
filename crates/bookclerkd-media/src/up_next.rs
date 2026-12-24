//! What the player's lists read beside the book itself: the books the
//! caller put up next, and the places they have been in an edition
//! (`docs/server/playback.md`).
//!
//! Both belong to the signed-in library user. A book outside the caller's
//! patron scope is neither listed nor taken into the queue, and an edition
//! outside it reads as unknown.

use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::HeaderMap;
use axum::Json;
use bookclerk_library::{
    FurthestHeard, LibraryStore, PlaybackMs, PlaybackQueueBody, PlayerKind, WorkPageQuery,
    MAX_PLAYBACK_BODY_BYTES,
};
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::{caller_scope, read_failed, summaries, WorkSummaryJson};
use crate::patron_places::places_here;
use crate::playback::{
    checked, edition_in_scope, language_param, listener, played_here, write_failed, BoundedJson,
    PlaybackError,
};

/// Most places one answer of the listening history holds.
const MAX_HISTORY: u64 = 30;

/// The books up next.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct PlaybackQueueJson {
    /// The books, the next one first. One the caller may no longer see is
    /// left out.
    works: Vec<WorkSummaryJson>,
}

/// Which of `ids` the caller may see, as the library lists them, in order.
///
/// # Errors
///
/// A 500 when the library cannot be read.
async fn visible(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
    ids: &[String],
    route: &'static str,
) -> Result<Vec<WorkSummaryJson>, PlaybackError> {
    let query = WorkPageQuery {
        scope: caller_scope(state, library, headers, route).await?,
        ..WorkPageQuery::default()
    };
    let rows = library
        .library_works_by_ids(ids, &query)
        .await
        .map_err(|err| read_failed(route, &err))?;
    summaries(state, library, None, None, rows, route).await
}

/// Reads the books the caller put up next in the player.
#[utoipa::path(
    get,
    path = "/api/playback/queue",
    responses(
        (status = 200, description = "The books, the next one first.", body = PlaybackQueueJson),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_queue(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
) -> Result<Json<PlaybackQueueJson>, PlaybackError> {
    const ROUTE: &str = "GET /api/playback/queue";
    let user_id = listener(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let ids = library
        .playback_queue(user_id)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?;
    let works = visible(&state, &library, &headers, &ids, ROUTE).await?;
    Ok(Json(PlaybackQueueJson { works }))
}

/// Replaces the books the caller put up next: adding, moving and taking one
/// out all send the whole list. Books the library does not hold, or the
/// caller may not see, are left out of the stored list and the answer.
#[utoipa::path(
    put,
    path = "/api/playback/queue",
    request_body = PlaybackQueueBody,
    responses(
        (status = 200, description = "The books after the change, the next one first.", body = PlaybackQueueJson),
        (status = 400, description = "The list has over 50 books, names one twice, or has an id that is empty or too long.", body = ErrorMessage, example = json!({"error": "a book can be up next only once"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 413, description = "The body is over 4096 bytes.", body = ErrorMessage, example = json!({"error": "the body is at most 4096 bytes"})),
        (status = 500, description = "The library could not be read or written.", body = ErrorMessage, example = json!({"error": "the listening state could not be written"})),
    ),
)]
pub(crate) async fn put_queue(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    BoundedJson(body): BoundedJson<PlaybackQueueBody, MAX_PLAYBACK_BODY_BYTES>,
) -> Result<Json<PlaybackQueueJson>, PlaybackError> {
    const ROUTE: &str = "PUT /api/playback/queue";
    // The same check the fuzz target drives (`parse_playback_queue_request`).
    let asked = checked(body.validate(), ROUTE)?;
    let user_id = listener(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let works = visible(&state, &library, &headers, &asked, ROUTE).await?;
    let ids: Vec<String> = works.iter().map(|work| work.id().to_owned()).collect();
    library
        .set_playback_queue(user_id, &ids)
        .await
        .map_err(|err| write_failed(ROUTE, &err))?;
    crate::live::poke(bookclerk_control_plane::LiveTopic::Playback);
    Ok(Json(PlaybackQueueJson { works }))
}

/// What a play session was heard on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
#[doc(hidden)]
pub enum HeardOnJson {
    /// The web app in a browser.
    Web,
    /// The desktop window.
    Desktop,
    /// A player app.
    App,
}

impl From<PlayerKind> for HeardOnJson {
    fn from(kind: PlayerKind) -> Self {
        match kind {
            PlayerKind::Web => Self::Web,
            PlayerKind::Desktop => Self::Desktop,
            PlayerKind::App => Self::App,
        }
    }
}

/// A place the caller stopped at.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct HeardPlaceJson {
    /// The play session that ended there.
    #[schema(example = "7c9e6679-7425-40de-944b-e07fc1f90ae7")]
    session_id: String,
    /// The place, in milliseconds on the timeline that plays now.
    #[schema(example = 754_000)]
    position_ms: u64,
    /// RFC 3339 time they were last heard there.
    #[schema(example = "2026-11-19T09:02:41+00:00")]
    at: String,
    /// The kind of player.
    player: HeardOnJson,
    /// The player's own name for itself; may be empty.
    #[schema(example = "Firefox")]
    player_name: String,
}

/// `GET /api/library/editions/{id}/history` answer.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct HeardPlacesJson {
    /// The places, the latest first, at most 30.
    places: Vec<HeardPlaceJson>,
}

/// `GET /api/library/editions/{id}/history` query.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[doc(hidden)]
pub struct HistoryQuery {
    /// The language that plays, 2 or 3 lowercase letters, when the copy
    /// offers a choice; the places are then on that language's timeline.
    #[param(example = "en")]
    language: Option<String>,
}

/// Reads where the caller stopped each time they listened to an edition, to
/// find a lost place again.
///
/// A place heard in another language, or on a copy cut differently, is
/// moved to the timeline that plays now; one that has no counterpart there
/// is left out.
#[utoipa::path(
    get,
    path = "/api/library/editions/{id}/history",
    params(("id" = String, Path, description = "Edition id (an `id` in a work's `editions`)."), HistoryQuery),
    responses(
        (status = 200, description = "The places, the latest first.", body = HeardPlacesJson),
        (status = 400, description = "The language is not 2 or 3 lowercase letters.", body = ErrorMessage, example = json!({"error": "language must be 2 or 3 lowercase letters"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 404, description = "No such edition.", body = ErrorMessage, example = json!({"error": "edition 5d2c8e1a-7b3f-4a6e-9c0d-1e2f3a4b5c6d not found"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_edition_history(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<HistoryQuery>,
) -> Result<Json<HeardPlacesJson>, PlaybackError> {
    const ROUTE: &str = "GET /api/library/editions/{id}/history";
    let asked = language_param(query.language)?;
    let user_id = listener(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let edition = edition_in_scope(&state, &library, &headers, &id, ROUTE).await?;
    let sessions = library
        .listening_history(user_id, &edition.edition_id, MAX_HISTORY)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?;
    if sessions.is_empty() {
        return Ok(Json(HeardPlacesJson { places: Vec::new() }));
    }
    let here = played_here(&state, &library, user_id, &edition, asked.as_deref(), ROUTE).await?;
    let stopped: Vec<FurthestHeard> = sessions
        .iter()
        .map(|session| FurthestHeard {
            position: session.position,
            language: session.language.clone(),
            cut: session.cut,
        })
        .collect();
    let positions: Vec<Option<PlaybackMs>> = places_here(&library, &edition, &here, stopped)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?;
    let places = sessions
        .into_iter()
        .zip(positions)
        .filter_map(|(session, position)| {
            Some(HeardPlaceJson {
                position_ms: position?.get(),
                at: session.updated_at.to_rfc3339(),
                player: session.client_kind.into(),
                player_name: session.client_name,
                session_id: session.id,
            })
        })
        .collect();
    Ok(Json(HeardPlacesJson { places }))
}
