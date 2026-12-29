//! Captions of a playing track, written from its transcript.
//!
//! `GET /api/playback/sessions/{id}/tracks/{index}/captions` answers the
//! WebVTT form of the transcript stored beside the track's audio file. It
//! stands behind the same check as the track's audio
//! ([`crate::playback::streaming_track`]), so the text of a book reaches
//! exactly the people who may listen to it, for as long as they may.
//!
//! Only a file listened to whole has captions: a sampled transcript holds
//! two minutes here and there, which reads as captions that stopped
//! working. A track that plays another audio stream of its file than the
//! default one has none either, since the transcript is of the default
//! stream.
//!
//! The cue rules are [`bookclerk_transcript::captions`]; this module only
//! authorizes, fetches and answers.

use std::collections::HashSet;
use std::sync::Arc;

use axum::extract::{Path as AxumPath, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use bookclerk_library::{FileTranscript, LibraryStore};
use bookclerk_transcript::captions;
use bookclerk_transcript::file::Transcript;
use bookclerk_transcript::plan::Mode;

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::read_failed;
use crate::playback::{refuse, streaming_track, PlaybackError, StreamingTrack};
use crate::playback_languages::CopyLanguages;

/// The media type of a WebVTT answer.
const VTT: HeaderValue = HeaderValue::from_static("text/vtt; charset=utf-8");

/// Whether `row` is a transcript captions are written from: the text of a
/// whole file, stored in a transcript file.
fn captioned(row: &FileTranscript) -> bool {
    row.transcript_key.is_some() && row.readable && row.mode == Mode::Full
}

/// The storage keys of the audio files of `edition_id` on `destination`
/// that have captions.
///
/// # Errors
///
/// When the library cannot be read.
pub(crate) async fn captioned_keys(
    library: &LibraryStore,
    edition_id: &str,
    destination: &str,
) -> Result<HashSet<String>, bookclerk_library::LibraryError> {
    Ok(library
        .edition_transcript(edition_id)
        .await?
        .into_iter()
        .filter(|row| row.destination == destination && captioned(row))
        .map(|row| row.storage_key)
        .collect())
}

/// The entity tag of captions written from the transcript write
/// `write_id`: the text changes only when the transcript is made again.
fn etag(write_id: &str) -> Option<HeaderValue> {
    HeaderValue::from_str(&format!("\"{write_id}-{}\"", captions::FORMAT)).ok()
}

/// Whether `headers` say the caller already holds the captions `tag`
/// names.
pub(crate) fn has_current(headers: &HeaderMap, tag: &HeaderValue) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(',')
                .map(|one| one.trim().trim_start_matches("W/"))
                .any(|one| one == "*" || one.as_bytes() == tag.as_bytes())
        })
}

/// Captions of one track of a play session, as WebVTT.
#[utoipa::path(
    get,
    path = "/api/playback/sessions/{id}/tracks/{index}/captions",
    params(
        ("id" = String, Path, description = "Session id from `POST /api/playback/sessions`."),
        ("index" = u32, Path, description = "The track's `index` in the session's `tracks`."),
        ("If-None-Match" = Option<String>, Header, description = "The `ETag` of captions the caller already holds."),
    ),
    responses(
        (status = 200, description = "The track's captions: WebVTT cues of at most two lines, timed from the start of the track.", content_type = "text/vtt", body = String, example = "WEBVTT\n\n00:00:01.200 --> 00:00:04.900\nIt is a truth universally acknowledged,\nthat a single man in possession\n"),
        (status = 304, description = "The captions the caller holds are current."),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 404, description = "No such session of the caller's (`unknown_session`), the index names no track of it (`unknown_track`), or the track has no captions (`no_captions`): its file was not transcribed whole, or it plays another language of the file than the one transcribed.", body = ErrorMessage, example = json!({"error": "no_captions"})),
        (status = 409, description = "The session no longer streams (`session_ended`); open a new session.", body = ErrorMessage, example = json!({"error": "session_ended"})),
        (status = 421, description = "Another node opened this session (`misdirected`).", body = ErrorMessage, example = json!({"error": "misdirected"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
        (status = 503, description = "Storage is unavailable, or the transcript file could not be read; retry (`unavailable`).", body = ErrorMessage, example = json!({"error": "unavailable"})),
    ),
)]
pub(crate) async fn get_session_track_captions(
    State(state): State<Arc<AppState>>,
    AxumPath((id, index)): AxumPath<(String, String)>,
    request: Request,
) -> Result<Response, PlaybackError> {
    const ROUTE: &str = "GET /api/playback/sessions/{id}/tracks/{index}/captions";
    let headers = request.headers();
    let library = state.library_snapshot().await;
    let StreamingTrack {
        session,
        tracks,
        index,
        destination,
        files_dir: _,
    } = streaming_track(&state, &library, headers, &id, &index, ROUTE).await?;
    let none = || refuse(StatusCode::NOT_FOUND, "no_captions");
    let unavailable = || refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
    let track = tracks
        .get(index)
        .ok_or_else(|| refuse(StatusCode::NOT_FOUND, "unknown_track"))?;
    let row = library
        .edition_transcript(&session.edition_id)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?
        .into_iter()
        .find(|row| {
            row.destination == session.destination && row.storage_key == track.key && captioned(row)
        })
        .ok_or_else(none)?;
    let keys: Vec<String> = tracks.iter().map(|track| track.key.clone()).collect();
    let another_stream =
        CopyLanguages::read(&library, &session.edition_id, &session.destination, &keys)
            .await
            .map_err(|err| read_failed(ROUTE, &err))?
            .stream_for(index, session.language.as_deref())
            .is_some_and(|stream| !stream.is_default);
    let Some(key) = row.transcript_key.as_deref().filter(|_| !another_stream) else {
        return Err(none());
    };
    let tag = etag(&row.write_id);
    let cache = |response: &mut Response| {
        let headers = response.headers_mut();
        // The text is the caller's to keep, and theirs alone; each use
        // asks again, so a session that ended stops showing it.
        headers.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-cache"),
        );
        if let Some(tag) = &tag {
            headers.insert(header::ETAG, tag.clone());
        }
    };
    if tag.as_ref().is_some_and(|tag| has_current(headers, tag)) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        cache(&mut response);
        return Ok(response);
    }
    let bytes = destination.backend.get(key).await.map_err(|err| {
        tracing::warn!(session_id = %session.id, key, error = %err, "could not fetch a transcript file");
        unavailable()
    })?;
    let transcript = Transcript::parse(&bytes).map_err(|err| {
        tracing::warn!(session_id = %session.id, key, error = %err, "a stored transcript file could not be read");
        unavailable()
    })?;
    let body = captions::to_vtt(&captions::cues(&transcript));
    let mut response = ([(header::CONTENT_TYPE, VTT)], body).into_response();
    cache(&mut response);
    Ok(response)
}
