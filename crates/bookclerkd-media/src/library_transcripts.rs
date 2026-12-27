//! An edition's transcript: what the library has, and asking for one
//! (`docs/adr/transcripts.md`).
//!
//! The text itself stays in the transcript files beside the audio; these
//! routes answer what was listened to and queue the `transcribe` job
//! ([`crate::transcribe`]). Only the operator, an Owner or an
//! Administrator may call them: a transcript costs the node processor
//! time the operator chooses to spend.

use std::sync::Arc;

use axum::extract::{Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use bookclerk_library::{EntityKind, JobTrigger, LibraryError, LibraryStore};
use serde::Serialize;

use crate::api::AppState;
use crate::http_error::ErrorMessage;

/// An error answer: a status and JSON body.
type TranscriptError = (StatusCode, Json<ErrorMessage>);

/// What the library has of an edition's transcript.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct EditionTranscriptJson {
    /// The edition.
    #[schema(example = "6c1f2e8a-4b3d-4f5e-8a9b-0c1d2e3f4a5b")]
    edition_id: String,
    /// Whether someone asked a full transcript of the edition.
    #[schema(example = false)]
    full_requested: bool,
    /// How much of the copy was listened to: `sample` (sixteen two-minute
    /// windows) or `full`. Absent when the edition has no transcript.
    #[schema(example = "sample")]
    mode: Option<&'static str>,
    /// Whether the copy's audio could be decoded. `false` for a copy the
    /// job could not read, which has no text.
    #[schema(example = true)]
    readable: bool,
    /// Full name of the speech model that wrote the text.
    #[schema(example = "@transcriber/parakeet-tdt-v3")]
    model: Option<String>,
    /// The model's revision when it wrote the text.
    #[schema(example = "sha256:5f0c2c8e9d1b")]
    revision: Option<String>,
    /// Audio files of the copy the transcript was made of.
    #[schema(example = 1)]
    files: u64,
    /// Words written, over all files.
    #[schema(example = 4_812)]
    words: u64,
    /// How much of the copy was listened to, in milliseconds.
    #[schema(example = 1_920_000)]
    covered_ms: u64,
    /// The copy's running time, in milliseconds.
    #[schema(example = 41_400_000)]
    duration_ms: u64,
    /// When the text was made (RFC 3339).
    #[schema(example = "2026-12-26T18:04:11+00:00")]
    computed_at: Option<String>,
}

/// A queued transcript.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct TranscribeJson {
    /// The `transcribe` job that does the work; it answers through the
    /// jobs API. A transcript already queued for the edition is returned
    /// rather than a second one.
    #[schema(example = "0f3c2a9e-5b1d-4c7e-8a6f-2d4b9e1c7a35")]
    job_id: String,
}

/// The Administrator behind `headers`, or the refusal.
///
/// # Returns
///
/// The Administrator's user id; `None` for the operator.
async fn administrator(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<Option<i64>, axum::response::ErrorResponse> {
    crate::auth::library_administrator(state, headers, None)
        .await
        .map_err(|refusal| {
            refusal
                .answer(|status| {
                    let message = if status == StatusCode::UNAUTHORIZED {
                        "sign in first"
                    } else if status == StatusCode::INTERNAL_SERVER_ERROR {
                        "your permissions could not be read"
                    } else {
                        "only an Administrator can manage transcripts"
                    };
                    (status, Json(ErrorMessage::new(message)))
                })
                .into()
        })
}

/// Maps a store error: 404 for a missing edition, 500 otherwise.
fn store_failed(route: &str, err: LibraryError) -> TranscriptError {
    match err {
        LibraryError::NotFound(_) => (
            StatusCode::NOT_FOUND,
            Json(ErrorMessage::new(err.to_string())),
        ),
        other => {
            tracing::error!(error = %other, route, "library transcript call failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorMessage::new("the library could not be read")),
            )
        }
    }
}

/// Fails with 404 unless `id` is an edition of the library.
async fn known_edition(
    library: &LibraryStore,
    route: &str,
    id: &str,
) -> Result<(), TranscriptError> {
    match library.playback_edition(id).await {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err(store_failed(
            route,
            LibraryError::not_found(EntityKind::Edition, id),
        )),
        Err(err) => Err(store_failed(route, err)),
    }
}

/// Says what the library has of an edition's transcript.
///
/// The text is not returned: it stays in the transcript files beside the
/// audio. An edition with no transcript answers with `mode` absent and
/// zero counts.
#[utoipa::path(
    get,
    path = "/api/library/editions/{id}/transcript",
    extensions(("x-bookclerk-access" = json!(crate::openapi::ADMINISTRATORS_RULE))),
    params(("id" = String, Path, description = "Edition id.")),
    responses(
        (status = 200, description = "What the library has.", body = EditionTranscriptJson),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The caller is not an Administrator.", body = ErrorMessage, example = json!({"error": "only an Administrator can manage transcripts"})),
        (status = 404, description = "No such edition.", body = ErrorMessage, example = json!({"error": "edition 6c1f2e8a-4b3d-4f5e-8a9b-0c1d2e3f4a5b not found"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_edition_transcript(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> axum::response::Result<Json<EditionTranscriptJson>> {
    const ROUTE: &str = "GET /api/library/editions/{id}/transcript";
    administrator(&state, &headers).await?;
    let library = state.library_snapshot().await;
    known_edition(&library, ROUTE, &id).await?;
    let files = library
        .edition_transcript(&id)
        .await
        .map_err(|err| store_failed(ROUTE, err))?;
    let full_requested = library
        .full_transcript_requested(&id)
        .await
        .map_err(|err| store_failed(ROUTE, err))?;
    let sum = |of: fn(&bookclerk_library::FileTranscript) -> u64| {
        files
            .iter()
            .fold(0_u64, |total, file| total.saturating_add(of(file)))
    };
    let first = files.first();
    Ok(Json(EditionTranscriptJson {
        full_requested,
        mode: first.map(|file| file.mode.as_str()),
        readable: first.is_some_and(|file| file.readable),
        model: first
            .map(|file| file.model.clone())
            .filter(|name| !name.is_empty()),
        revision: first
            .map(|file| file.revision.clone())
            .filter(|revision| !revision.is_empty()),
        files: u64::try_from(files.len()).unwrap_or(u64::MAX),
        words: sum(|file| file.words),
        covered_ms: sum(|file| file.covered_ms),
        duration_ms: sum(|file| file.duration_ms),
        computed_at: first.map(|file| file.computed_at.clone()),
        edition_id: id,
    }))
}

/// What a caller is told when the job queue has no room.
const QUEUE_FULL: &str = "the job queue is full; try again later";

/// What a caller who asked for a full transcript is told when the job
/// queue has no room: the wish is recorded before the job is queued, so
/// a later walk still makes the full transcript.
const QUEUE_FULL_WISH_KEPT: &str = "the full transcript is recorded as wanted, but the job queue \
     is full; ask again later to start it now";

/// Queues a `transcribe` job for `id` on this node, after recording that
/// a full transcript is wanted when `full`.
async fn queue(
    state: &AppState,
    headers: &HeaderMap,
    route: &'static str,
    id: &str,
    full: bool,
) -> axum::response::Result<(StatusCode, Json<TranscribeJson>)> {
    let user_id = administrator(state, headers).await?;
    let library = state.library_snapshot().await;
    known_edition(&library, route, id).await?;
    let failed = |err: &dyn std::fmt::Display| {
        tracing::error!(error = %err, route, "could not queue a transcript");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorMessage::new("the library could not be changed")),
        )
    };
    if full {
        library
            .request_full_transcript(id)
            .await
            .map_err(|err| failed(&err))?;
    }
    let files_dir = state.config.read().await.paths().files_dir.clone();
    let node_id = bookclerk_control_plane::load_or_create_node_identity(&files_dir)
        .map_err(|err| failed(&err))?
        .node_id;
    let admitted =
        crate::transcribe::enqueue_transcribe(state, &node_id, Some(id), JobTrigger::Api)
            .await
            .map_err(|err| failed(&err))?;
    let job_id = match admitted {
        crate::jobs::AdmitJob::Created(job_id) | crate::jobs::AdmitJob::Duplicate(job_id) => job_id,
        crate::jobs::AdmitJob::QueueFull => {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                Json(ErrorMessage::new(if full {
                    QUEUE_FULL_WISH_KEPT
                } else {
                    QUEUE_FULL
                })),
            )
                .into())
        }
    };
    tracing::info!(edition_id = %id, ?user_id, %job_id, full, "transcript queued");
    Ok((StatusCode::ACCEPTED, Json(TranscribeJson { job_id })))
}

/// Queues a transcript of the edition's stored copy on this node, now.
///
/// The job listens to sixteen two-minute windows spread over the book,
/// or to all of it when a full transcript was asked for, and replaces any
/// transcript the edition has. It runs whatever else the node is doing,
/// unlike the background walk that `media.transcripts` governs. It fails
/// when no plugin on this node serves a speech-to-text model or the node
/// holds no whole copy of the edition.
#[utoipa::path(
    post,
    path = "/api/library/editions/{id}/transcript",
    extensions(("x-bookclerk-access" = json!(crate::openapi::ADMINISTRATORS_RULE))),
    params(("id" = String, Path, description = "Edition id.")),
    responses(
        (status = 202, description = "The transcript is queued.", body = TranscribeJson),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The caller is not an Administrator.", body = ErrorMessage, example = json!({"error": "only an Administrator can manage transcripts"})),
        (status = 404, description = "No such edition.", body = ErrorMessage, example = json!({"error": "edition 6c1f2e8a-4b3d-4f5e-8a9b-0c1d2e3f4a5b not found"})),
        (status = 503, description = "The job queue is full.", body = ErrorMessage, example = json!({"error": QUEUE_FULL})),
        (status = 500, description = "The job could not be queued.", body = ErrorMessage, example = json!({"error": "the library could not be changed"})),
    ),
)]
pub(crate) async fn post_edition_transcript(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> axum::response::Result<(StatusCode, Json<TranscribeJson>)> {
    const ROUTE: &str = "POST /api/library/editions/{id}/transcript";
    queue(&state, &headers, ROUTE, &id, false).await
}

/// Asks a full transcript of the edition and queues it on this node, now.
///
/// The request stands: a copy acquired later is transcribed in full by
/// the background walk too. The job listens to the whole book, which
/// takes minutes to an hour of processor time, and replaces any
/// transcript the edition has.
#[utoipa::path(
    post,
    path = "/api/library/editions/{id}/transcript/full",
    extensions(("x-bookclerk-access" = json!(crate::openapi::ADMINISTRATORS_RULE))),
    params(("id" = String, Path, description = "Edition id.")),
    responses(
        (status = 202, description = "The full transcript is asked for and queued.", body = TranscribeJson),
        (status = 401, description = "No one is signed in.", body = ErrorMessage, example = json!({"error": "sign in first"})),
        (status = 403, description = "The caller is not an Administrator.", body = ErrorMessage, example = json!({"error": "only an Administrator can manage transcripts"})),
        (status = 404, description = "No such edition.", body = ErrorMessage, example = json!({"error": "edition 6c1f2e8a-4b3d-4f5e-8a9b-0c1d2e3f4a5b not found"})),
        (status = 503, description = "The job queue is full. The full transcript stays recorded as wanted, so a later walk makes it.", body = ErrorMessage, example = json!({"error": QUEUE_FULL_WISH_KEPT})),
        (status = 500, description = "The job could not be queued.", body = ErrorMessage, example = json!({"error": "the library could not be changed"})),
    ),
)]
pub(crate) async fn post_edition_transcript_full(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> axum::response::Result<(StatusCode, Json<TranscribeJson>)> {
    const ROUTE: &str = "POST /api/library/editions/{id}/transcript/full";
    queue(&state, &headers, ROUTE, &id, true).await
}
