//! The built-in player's routes (`docs/adr/playback.md`): what a signed-in
//! person may play, their play sessions, the audio itself, their progress
//! and their bookmarks.
//!
//! | Route | What it does |
//! |---|---|
//! | `GET /api/library/editions/{id}/playback` | Whether this node can play the edition for the caller, its tracks, and the caller's progress and bookmarks |
//! | `POST /api/playback/sessions` | Opens a play session: the tracks with their stream paths, and where to start |
//! | `POST /api/playback/sessions/{id}/sync` | Reports the position while playing |
//! | `POST /api/playback/sessions/{id}/close` | The last report; the session ends |
//! | `GET /api/playback/sessions/{id}/tracks/{n}` | One track's bytes, whole or by `Range` |
//! | `GET /api/playback/progress` | The caller's progress, most recent first (Continue listening) |
//! | `PUT`, `DELETE /api/playback/progress/{edition_id}` | Sets or forgets the caller's progress outright |
//! | `GET`, `POST /api/library/editions/{id}/bookmarks` | The caller's bookmarks in an edition |
//! | `PUT`, `DELETE /api/playback/bookmarks/{id}` | Changes or removes one |
//!
//! What is up next and where the listener has been are
//! [`crate::up_next`]'s routes.
//!
//! Everything here belongs to the signed-in library user: the operator
//! token has no user and is answered 403. An edition outside the caller's
//! patron scope reads as unknown (404), exactly as on the library's pages.
//!
//! **One check.** Whether a person may play an edition, and which files
//! that means, is decided in one place
//! ([`bookclerk_control_plane::plan_playback`], the rule a copy
//! grant uses). The manifest, a new session and every stream request run
//! it, so a right that ends stops the next request rather than waiting for
//! a session to close.
//!
//! **Streams.** A track request must come from the session's own person,
//! on the node that opened the session, while the session is open and was
//! last reported within [`STREAM_IDLE_SECS`]; the edition's files must
//! still be the ones the session listed. Any of these failing is 409
//! `session_ended`: the player opens a new session, which then gives the
//! real answer. Bytes are streamed from the destination, never staged
//! here, by the same code a copy download uses
//! ([`crate::node_api::copies::serve_file`]).
//!
//! **Languages.** A copy whose files hold a stream per language (an MP4
//! kept with every audio track) plays one language at a time
//! ([`crate::playback_languages`]): the manifest names the languages, a
//! session records the one it plays, and each of its tracks is served as
//! the single-stream view of that language's stream
//! ([`crate::stream_views`]). The listener's position records the
//! language it was measured in; a session in another language starts at
//! the same point of the same chapter, or at the start when the two
//! languages' chapters cannot be matched.
//!
//! The session cookie is the credential on every route, the stream route
//! included, so an `<audio>` element on the app's own origin plays with no
//! token in a URL.

use std::sync::Arc;

use axum::extract::{FromRequest, Path as AxumPath, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_control_plane::{
    authorize_playback, load_or_create_node_identity, plan_playback, PlaybackPlan, PlaybackTrack,
};
use bookclerk_library::ChangeOrigin;
use bookclerk_library::{
    parse_progress_cursor, parse_track_path, progress_cursor_token, BookmarkEditBody,
    BookmarkPlace, CopyTimelineCut, EditionProgress, EditionProgressEdit, EntityKind, LibraryError,
    LibraryStore, NewBookmarkBody, NewPlaybackSession, OfflineListening, OpenSessionBody,
    PlaybackChange, PlaybackEdition, PlaybackMs, PlaybackSession, PlaybackSyncBody, PlayedCopy,
    PlayerKind, PositionCopy, ProgressEditBody, ProgressEvent, MAX_PLAYBACK_BODY_BYTES,
    MAX_PLAYBACK_SYNC_BYTES, MAX_PLAYBACK_TRACKS,
};
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::bookmark_places::{bookmarks_here, heard_here, language_to_store, PlacedBookmark};
use crate::http_error::ErrorMessage;
use crate::library_works::{caller_scope, caller_user_id, read_failed, require_in_scope};
use crate::node_api::copies::serve_file;
use crate::node_api::uploads::{owner_destinations, OwnerDestination};
use crate::playback_languages::{chapters_in, map_by_chapter, CopyLanguages};

/// Seconds after its last report that a session still streams. A player
/// reports every few seconds while it plays; one silent for a day opens a
/// new session to go on.
#[doc(hidden)]
pub const STREAM_IDLE_SECS: i64 = 24 * 60 * 60;

/// Default page size of `GET /api/playback/progress`.
const DEFAULT_PROGRESS_LIMIT: u64 = 20;

/// Largest page size of `GET /api/playback/progress`.
const MAX_PROGRESS_LIMIT: u64 = 100;

/// An error answer of these routes: status and JSON message.
pub(crate) type PlaybackError = (StatusCode, Json<ErrorMessage>);

/// A JSON request body of at most `MAX` bytes: the length limit of the
/// sans-IO parser the fuzz target drives, applied before the same JSON
/// reading, so the route accepts no body the parser refuses for its size.
///
/// A longer body is answered `413`; everything else is [`Json`]'s own
/// answer (`415` without the JSON content type, `400` for bytes that are
/// not JSON, `422` for JSON of another shape).
#[doc(hidden)]
pub struct BoundedJson<T, const MAX: usize>(
    /// The body, read from JSON.
    pub T,
);

impl<S, T, const MAX: usize> FromRequest<S> for BoundedJson<T, MAX>
where
    S: Send + Sync,
    T: serde::de::DeserializeOwned,
{
    type Rejection = Response;

    async fn from_request(request: Request, state: &S) -> Result<Self, Self::Rejection> {
        let (parts, body) = request.into_parts();
        // One byte past the limit is enough to know the body is too long.
        let bytes = axum::body::to_bytes(body, MAX.saturating_add(1))
            .await
            .map_err(|_| too_long(MAX))?;
        if bytes.len() > MAX {
            return Err(too_long(MAX));
        }
        let request = Request::from_parts(parts, axum::body::Body::from(bytes));
        match Json::<T>::from_request(request, state).await {
            Ok(Json(body)) => Ok(Self(body)),
            Err(rejection) => Err(rejection.into_response()),
        }
    }
}

/// The 413 a body over `max` bytes gets.
fn too_long(max: usize) -> Response {
    refuse(
        StatusCode::PAYLOAD_TOO_LARGE,
        format!("the body is at most {max} bytes"),
    )
    .into_response()
}

/// An error answer with `status` and `message`.
pub(crate) fn refuse(status: StatusCode, message: impl Into<String>) -> PlaybackError {
    (status, Json(ErrorMessage::new(message.into())))
}

/// The 404 an unknown edition gets, and one outside the caller's scope.
fn no_edition(id: &str) -> PlaybackError {
    (
        StatusCode::NOT_FOUND,
        Json(ErrorMessage::new(LibraryError::not_found(
            EntityKind::Edition,
            id,
        ))),
    )
}

/// Logs a failed write and returns the 500 answer.
pub(crate) fn write_failed(route: &str, err: &LibraryError) -> PlaybackError {
    tracing::error!(error = %err, route, "playback write failed");
    refuse(
        StatusCode::INTERNAL_SERVER_ERROR,
        "the listening state could not be written",
    )
}

/// The signed-in library user, or the 403 a session without one gets.
///
/// In the desktop window ([`bookclerkd_core::embedded::in_window`]) the listener is the
/// patron the window is signed in as, whoever the request acts as: while
/// that patron is elevated to the operator, or impersonating someone from
/// the elevation, their own listening state stays theirs
/// (`elevated_from_user_id`). Before the library has an Owner the window
/// is the operator token and has nothing to play as. A browser's request
/// plays as the caller, so impersonation there plays as the
/// person impersonated, as every other per-person route does.
///
/// # Errors
///
/// A 403 for the operator token, an operator session nobody elevated
/// from (in the window), or a session linked to no library user.
#[doc(hidden)]
pub async fn listener(state: &AppState, headers: &HeaderMap) -> Result<i64, PlaybackError> {
    let no_user = || {
        refuse(
            StatusCode::FORBIDDEN,
            "this session has no library user to keep listening state for",
        )
    };
    if bookclerkd_core::embedded::in_window() {
        // The window plays as its own patron even while elevated or
        // impersonating: the listening state belongs to the person at
        // this computer, who started the elevation.
        let auth = state.auth_snapshot().await;
        // A session that could not be checked is refused by the lookup below.
        if let Ok(Some(op)) = crate::auth::resolve_operator_session(state, &auth, headers).await {
            return op.elevated_from_user_id.ok_or_else(no_user);
        }
    }
    caller_user_id(state, headers).await?.ok_or_else(no_user)
}

/// The edition `id` when it exists and the caller's patron scope shows
/// its work; the same 404 otherwise.
///
/// # Errors
///
/// A 404 for an unknown or hidden edition, a 401 when the session ended,
/// a 500 when the library cannot be read.
#[doc(hidden)]
pub async fn edition_in_scope(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
    id: &str,
    route: &str,
) -> Result<PlaybackEdition, PlaybackError> {
    let edition = library
        .playback_edition(id)
        .await
        .map_err(|err| read_failed(route, &err))?
        .ok_or_else(|| no_edition(id))?;
    let scope = caller_scope(state, library, headers, route).await?;
    // An edition between two works has no work to check a scope against:
    // only a caller no scope limits may see it.
    match (&edition.work_id, scope.as_ref()) {
        (Some(work_id), scope) => {
            require_in_scope(library, scope, work_id, EntityKind::Edition, id, route).await?;
        }
        (None, Some(_)) => return Err(no_edition(id)),
        (None, None) => {}
    }
    Ok(edition)
}

/// The first of this node's destinations, in its own order, that `plan`
/// lists tracks on.
#[doc(hidden)]
pub fn playable_here<'a>(
    plan: &'a PlaybackPlan,
    destinations: &'a [OwnerDestination],
) -> Option<(&'a OwnerDestination, &'a [PlaybackTrack])> {
    destinations.iter().find_map(|destination| {
        plan.destinations
            .get(&destination.id)
            .filter(|tracks| !tracks.is_empty() && tracks.len() <= MAX_PLAYBACK_TRACKS)
            .map(|tracks| (destination, tracks.as_slice()))
    })
}

/// Sets a listener's progress outright. A position is one in the copy this
/// node would play them, whose timeline it is stored on; where it plays
/// none, it stays on the timeline of the position it replaces, and when its
/// destinations can't be read it is on a copy with an unknown cut.
/// `heard` is the listening the library did not see that ended at the
/// position, which dates a finish and moves the shelf; `None` for progress
/// set outright.
///
/// # Errors
///
/// Returns the read or write error.
pub(crate) async fn store_progress(
    state: &AppState,
    library: &LibraryStore,
    user_id: i64,
    edition_id: &str,
    work_id: Option<&str>,
    edit: &EditionProgressEdit,
    heard: Option<OfflineListening>,
) -> Result<PlaybackChange, LibraryError> {
    let plan = match edit.position {
        Some(_) => plan_playback(library, user_id, edition_id).await?,
        None => None,
    };
    let destinations = match plan {
        Some(_) => owner_destinations(state).await.map(Some),
        None => Ok(None),
    };
    let copy = match (&plan, &destinations) {
        (Some(plan), Ok(Some(destinations))) => playable_here(plan, destinations).map_or(
            PositionCopy::AsStored,
            |(destination, tracks)| {
                PositionCopy::On(PlayedCopy {
                    destination: &destination.id,
                    key: tracks.first().map(|track| track.key.as_str()),
                })
            },
        ),
        (_, Err(err)) => {
            // The player had a copy, but which one can't be told now: the
            // replaced position's cut may be another copy's.
            tracing::warn!(error = %err, "no destination to time a position by");
            PositionCopy::Unknown
        }
        (_, Ok(_)) => PositionCopy::AsStored,
    };
    library
        .store_edition_progress(user_id, edition_id, work_id, edit, copy, heard)
        .await
}

/// The media types a track is stated as; the stream route's document
/// lists exactly these.
const TRACK_MEDIA_TYPES: [&str; 9] = [
    "audio/mp4",
    "audio/mpeg",
    "audio/aac",
    "audio/flac",
    "audio/ogg",
    "audio/wav",
    "audio/x-matroska",
    "audio/webm",
    "application/octet-stream",
];

/// The media type to state for a track: the probe's when it is one of
/// [`TRACK_MEDIA_TYPES`], else one read from the key's extension, else
/// `application/octet-stream`. Never a value taken from stored data as
/// is.
#[doc(hidden)]
pub fn track_content_type(track: &PlaybackTrack) -> HeaderValue {
    let probed = track.content_type.as_deref().and_then(|probed| {
        let essence = probed.split(';').next().unwrap_or_default().trim();
        TRACK_MEDIA_TYPES
            .iter()
            .find(|known| known.eq_ignore_ascii_case(essence))
    });
    if let Some(known) = probed {
        return HeaderValue::from_static(known);
    }
    let extension = track
        .key
        .rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, extension)| extension.to_ascii_lowercase())
        .unwrap_or_default();
    HeaderValue::from_static(match extension.as_str() {
        "m4b" | "m4a" | "mp4" => "audio/mp4",
        "mp3" => "audio/mpeg",
        "aac" => "audio/aac",
        "flac" => "audio/flac",
        "ogg" | "oga" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        "mka" | "mkv" => "audio/x-matroska",
        "webm" => "audio/webm",
        _ => "application/octet-stream",
    })
}

/// One person's progress in one edition.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct ProgressJson {
    /// The edition.
    #[schema(example = "5d2c8e1a-7b3f-4a6e-9c0d-1e2f3a4b5c6d")]
    edition_id: String,
    /// The edition's work, when known: what a Continue listening shelf
    /// reads the title and cover from.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    work_id: Option<String>,
    /// Position on the edition's timeline, in milliseconds.
    #[schema(example = 754_000)]
    position_ms: u64,
    /// The edition's runtime in milliseconds as the last player reported
    /// it; null until one has.
    #[schema(example = 41_400_000)]
    duration_ms: Option<u64>,
    /// True once the caller reached the end of this edition.
    #[schema(example = false)]
    is_finished: bool,
    /// When the caller first played it (RFC 3339).
    #[schema(example = "2026-11-19T08:15:00+00:00")]
    started_at: String,
    /// When the caller last reached the end (RFC 3339).
    #[schema(example = json!(null))]
    finished_at: Option<String>,
    /// When the progress last changed (RFC 3339).
    #[schema(example = "2026-11-19T09:02:41+00:00")]
    updated_at: String,
    /// The language of the recording the position was measured in, when
    /// the edition's files hold a stream per language (`en`); null
    /// otherwise.
    #[schema(example = json!(null))]
    language: Option<String>,
}

/// The wire form of a progress row.
fn progress_json(progress: EditionProgress, work_id: Option<String>) -> ProgressJson {
    ProgressJson {
        edition_id: progress.edition_id,
        work_id,
        position_ms: progress.position.get(),
        duration_ms: progress.duration.map(PlaybackMs::get),
        is_finished: progress.is_finished,
        started_at: progress.started_at.to_rfc3339(),
        finished_at: progress.finished_at.map(|at| at.to_rfc3339()),
        updated_at: progress.updated_at.to_rfc3339(),
        language: progress.language,
    }
}

/// A place the caller marked in an edition.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct BookmarkJson {
    /// Bookmark id.
    #[schema(example = "9a1b2c3d-4e5f-4a6b-8c7d-0e1f2a3b4c5d")]
    id: String,
    /// The edition it is in.
    #[schema(example = "5d2c8e1a-7b3f-4a6e-9c0d-1e2f3a4b5c6d")]
    edition_id: String,
    /// The marked place, in milliseconds from the edition's start, on the
    /// timeline of `language`: one made in another language is at the same
    /// point of the same chapter.
    #[schema(example = 754_000)]
    position_ms: u64,
    /// The language `position_ms` is measured in (`en`); null when the
    /// edition's copy has no choice of languages.
    #[schema(example = json!(null))]
    language: Option<String>,
    /// The caller's note; may be empty.
    #[schema(example = "The storm")]
    title: String,
    /// When it was made (RFC 3339).
    #[schema(example = "2026-11-19T09:02:41+00:00")]
    created_at: String,
}

/// The wire form of a bookmark.
fn bookmark_json(placed: PlacedBookmark) -> BookmarkJson {
    let PlacedBookmark {
        bookmark,
        position,
        language,
    } = placed;
    BookmarkJson {
        id: bookmark.id,
        edition_id: bookmark.edition_id,
        position_ms: position.get(),
        language,
        title: bookmark.title,
        created_at: bookmark.created_at.to_rfc3339(),
    }
}

/// One audio file of an edition, as a player sees it.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct TrackJson {
    /// The track's place in play order, from 0.
    #[schema(example = 0)]
    index: usize,
    /// Path to stream it from, on this origin; only in a session's answer.
    #[schema(example = "/api/playback/sessions/7c9e6679-7425-40de-944b-e07fc1f90ae7/tracks/0")]
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    /// Path to the track's captions (WebVTT), on this origin; only in a
    /// session's answer, and only when the track has a transcript of the
    /// whole file.
    #[schema(
        example = "/api/playback/sessions/7c9e6679-7425-40de-944b-e07fc1f90ae7/tracks/0/captions"
    )]
    #[serde(skip_serializing_if = "Option::is_none")]
    captions: Option<String>,
    /// Media type the stream states, such as `audio/mp4`.
    #[schema(example = "audio/mp4")]
    content_type: String,
    /// Average bitrate in kilobits per second, once probed.
    #[schema(example = 125)]
    bitrate_kbps: Option<u32>,
    /// True for a lossless encoding.
    #[schema(example = false)]
    lossless: bool,
}

/// The wire form of `tracks`, with stream paths when `session_id` is
/// given, and a captions path for each track `captioned` holds the place
/// of.
fn tracks_json(
    tracks: &[PlaybackTrack],
    session_id: Option<&str>,
    captioned: &[usize],
) -> Vec<TrackJson> {
    tracks
        .iter()
        .enumerate()
        .map(|(index, track)| TrackJson {
            index,
            path: session_id.map(|id| format!("/api/playback/sessions/{id}/tracks/{index}")),
            captions: session_id
                .filter(|_| captioned.contains(&index))
                .map(|id| format!("/api/playback/sessions/{id}/tracks/{index}/captions")),
            content_type: track_content_type(track)
                .to_str()
                .unwrap_or("application/octet-stream")
                .to_string(),
            bitrate_kbps: track.bitrate_kbps,
            lossless: track.lossless,
        })
        .collect()
}

/// `GET /api/library/editions/{id}/playback` answer.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct PlaybackManifestJson {
    /// The edition.
    #[schema(example = "5d2c8e1a-7b3f-4a6e-9c0d-1e2f3a4b5c6d")]
    edition_id: String,
    /// Its work.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    work_id: Option<String>,
    /// The edition's display title.
    #[schema(example = "The Left Hand of Darkness")]
    title: String,
    /// True when this node holds a copy the caller may play. False when
    /// the library has not acquired the edition, no destination of this
    /// node holds it, or the caller may not take it.
    #[schema(example = true)]
    playable: bool,
    /// Runtime in milliseconds: the last player's report when the caller
    /// has one, else the catalog's, to the minute; null when neither is
    /// known.
    #[schema(example = 41_400_000)]
    duration_ms: Option<u64>,
    /// The tracks in play order, those of `language` when each language
    /// has files of its own; empty when not playable. A session's answer
    /// adds the stream paths.
    tracks: Vec<TrackJson>,
    /// The caller's progress; null before they first play it.
    progress: Option<ProgressJson>,
    /// The caller's bookmarks on the timeline of `language`, in timeline
    /// order. One made in another language is at the same point of the same
    /// chapter, and left out when the two languages' chapters do not match.
    bookmarks: Vec<BookmarkJson>,
    /// The chapters the edition plays in `language`, in pre-order, each
    /// ending where the next starts and the last at `duration_ms`; empty
    /// when it has none in that language.
    chapters: Vec<bookclerk_library::ChapterSpan>,
    /// The languages the caller can choose between (normalized codes,
    /// `en`), the files' default first: only when this node's copy holds
    /// a stream per language or was written once per language; empty
    /// otherwise, and a player shows no choice.
    #[schema(example = json!(["en", "es"]))]
    languages: Vec<String>,
    /// The language a session would play and `duration_ms` and `chapters`
    /// describe: the `language` asked for, else the one the caller's
    /// position is in, else the edition's own, else the files' default.
    /// Null when `languages` is empty.
    #[schema(example = "en")]
    language: Option<String>,
}

/// Query string of `GET /api/library/editions/{id}/playback` and
/// `GET /api/library/editions/{id}/bookmarks`.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[doc(hidden)]
pub struct ManifestQuery {
    /// The language to describe, one of the manifest's `languages`; one
    /// the copy does not hold reads as left out.
    #[param(example = "es")]
    pub(crate) language: Option<String>,
}

/// The listener's progress as the copy on `destination` times it
/// ([`LibraryStore::edition_progress_on`]). Of a copy written once per
/// language, that is the recording in the language the position was
/// measured in, whichever plays now.
///
/// # Arguments
///
/// * `destination` - The destination the copy is on.
/// * `keys` - The keys the copy plays by default.
/// * `languages` - What the copy holds.
///
/// # Errors
///
/// Returns the read error.
pub(crate) async fn progress_in_copy(
    library: &LibraryStore,
    user_id: i64,
    edition_id: &str,
    destination: &str,
    keys: &[String],
    languages: &CopyLanguages,
) -> Result<Option<EditionProgress>, LibraryError> {
    let stored = if languages.written_per_language() {
        library.edition_progress(user_id, edition_id).await?
    } else {
        None
    };
    let measured = stored.as_ref().and_then(|p| p.language.as_deref());
    let played = PlayedCopy {
        destination,
        key: languages
            .own_keys(measured)
            .unwrap_or(keys)
            .first()
            .map(String::as_str),
    };
    library
        .edition_progress_on(user_id, edition_id, played)
        .await
}

/// The duration and chapters a copy plays in `language`.
///
/// # Arguments
///
/// * `copy` - The copy's destination and keys; `None` when this node has
///   none. A language with files of its own is timed by those.
/// * `languages` - What the copy holds.
/// * `language` - The language chosen; `None` for a copy without a choice.
/// * `stored` - The listener's progress, whose reported runtime stands
///   when it was measured in `language` (one with no language was
///   measured on the default stream).
///
/// # Errors
///
/// Returns the read error.
pub(crate) async fn timeline(
    library: &LibraryStore,
    edition: &PlaybackEdition,
    copy: Option<(&str, &[String])>,
    languages: &CopyLanguages,
    language: Option<&str>,
    stored: Option<&EditionProgress>,
) -> Result<(Option<PlaybackMs>, Vec<bookclerk_library::ChapterSpan>), LibraryError> {
    // A position recorded with no language was measured on the default
    // stream, and so was its runtime.
    let reported = stored
        .filter(|progress| {
            language.is_none()
                || progress
                    .language
                    .as_deref()
                    .or_else(|| languages.default_language())
                    == language
        })
        .and_then(|progress| progress.duration);
    let duration = reported
        .or_else(|| {
            language
                .and_then(|language| languages.duration_ms(Some(language)))
                .and_then(PlaybackMs::new)
        })
        .or(edition.runtime);
    let copy =
        copy.map(|(destination, keys)| (destination, languages.own_keys(language).unwrap_or(keys)));
    let chapters = chapters_in(
        library,
        &edition.edition_id,
        copy,
        &languages.chapter_language(language, edition),
        language,
    )
    .await?
    .map(|resolved| {
        let end = duration.map(PlaybackMs::get).or(resolved.runtime_ms);
        resolved.list.spans(end)
    })
    .unwrap_or_default();
    Ok((duration, chapters))
}

/// Where a session in `language` starts when the listener's stored
/// position was measured in another: the same point of the same chapter
/// ([`map_by_chapter`]), or the start. A position recorded with no
/// language was measured on the default stream; when that stream names
/// no language either, the position's timeline is unknown and the session
/// starts at the beginning.
///
/// # Returns
///
/// The language the position was measured in (`None` when unknown), the
/// position, and where it falls in `language` (`None`: start at the
/// beginning); `None` when the session goes on from the stored position
/// as it is (same language, no choice, a finished edition or nothing
/// stored).
///
/// # Errors
///
/// Returns the read error.
pub(crate) async fn language_move(
    library: &LibraryStore,
    edition: &PlaybackEdition,
    copy: Option<(&str, &[String])>,
    languages: &CopyLanguages,
    stored: Option<&EditionProgress>,
    language: Option<&str>,
) -> Result<Option<(Option<String>, PlaybackMs, Option<PlaybackMs>)>, LibraryError> {
    let (Some(stored), Some(language)) = (stored, language) else {
        return Ok(None);
    };
    if stored.is_finished {
        return Ok(None);
    }
    let Some(was) = stored
        .language
        .clone()
        .or_else(|| languages.default_language().map(str::to_owned))
    else {
        // Measured on a stream that names no language: no timeline to map
        // from, and copying it would place it on another's.
        return Ok(Some((None, stored.position, None)));
    };
    if was == language {
        return Ok(None);
    }
    let (_, from) = timeline(library, edition, copy, languages, Some(&was), Some(stored)).await?;
    let (_, to) = timeline(library, edition, copy, languages, Some(language), None).await?;
    let mapped = map_by_chapter(stored.position, &from, &to);
    Ok(Some((Some(was), stored.position, mapped)))
}

/// A `language` query or body value as a normalized code: 2 or 3
/// lowercase ASCII letters.
///
/// # Errors
///
/// A 400 for anything else.
pub(crate) fn language_param(language: Option<String>) -> Result<Option<String>, PlaybackError> {
    match language {
        Some(code)
            if !(2..=3).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_lowercase()) =>
        {
            Err(refuse(
                StatusCode::BAD_REQUEST,
                "language must be 2 or 3 lowercase letters",
            ))
        }
        other => Ok(other),
    }
}

/// What this node plays of an edition for one listener, and the timeline
/// it plays on.
pub(crate) struct PlayedHere {
    /// The copy's tracks in play order; empty when nothing plays here.
    tracks: Vec<TrackJson>,
    /// The listener's progress, on the copy's timeline.
    progress: Option<EditionProgress>,
    /// The copy's destination and its files' keys; `None` when nothing
    /// plays here.
    pub copy: Option<(String, Vec<String>)>,
    /// What the copy leaves out of the store's timeline, when known.
    pub cut: Option<CopyTimelineCut>,
    /// What the copy's files hold.
    pub languages: CopyLanguages,
    /// The language that plays; `None` for a copy without a choice.
    pub language: Option<String>,
    /// The timeline's length, when known.
    pub duration: Option<PlaybackMs>,
    /// The chapters it plays.
    pub chapters: Vec<bookclerk_library::ChapterSpan>,
}

/// Works out what this node plays of an edition for a listener: the first
/// copy they may play, in the language they asked for or left off in.
///
/// # Arguments
///
/// * `user_id` - The listener.
/// * `edition` - The edition, already checked against their scope.
/// * `asked` - The language they asked for (a normalized code).
/// * `route` - The route, for the log.
///
/// # Errors
///
/// Returns the read error.
pub(crate) async fn played_in(
    state: &AppState,
    library: &LibraryStore,
    user_id: i64,
    edition: &PlaybackEdition,
    asked: Option<&str>,
    route: &'static str,
) -> Result<PlayedHere, LibraryError> {
    let plan = plan_playback(library, user_id, &edition.edition_id).await?;
    // The destination this node plays the copy from, with its default
    // tracks' keys.
    let found = match &plan {
        Some(plan) => match owner_destinations(state).await {
            Ok(destinations) => playable_here(plan, &destinations).map(|(destination, tracks)| {
                let keys: Vec<String> = tracks.iter().map(|track| track.key.clone()).collect();
                (plan, destination.id.clone(), keys)
            }),
            Err(err) => {
                tracing::warn!(error = %err, route, "no output destination to play from");
                None
            }
        },
        None => None,
    };
    let languages = match &found {
        Some((plan, destination, _)) => {
            CopyLanguages::read_plan(library, plan, destination).await?
        }
        None => CopyLanguages::default(),
    };
    // Where the listener is in the copy a session here would play.
    let progress = match &found {
        Some((plan, destination, keys)) => {
            progress_in_copy(
                library,
                user_id,
                &plan.edition_id,
                destination,
                keys,
                &languages,
            )
            .await
        }
        None => library.edition_progress(user_id, &edition.edition_id).await,
    }?;
    let language = languages.choose(
        asked,
        progress.as_ref().and_then(|p| p.language.as_deref()),
        &[],
        edition.language.as_deref(),
    );
    // The tracks that play, which are the language's own where the copy
    // was written once per language.
    let (tracks, copy) = found
        .and_then(|(plan, destination, _)| {
            let (tracks, _) = plan.playing_in(&destination, language.as_deref())?;
            let keys: Vec<String> = tracks.iter().map(|track| track.key.clone()).collect();
            Some((tracks_json(tracks, None, &[]), Some((destination, keys))))
        })
        .unwrap_or_default();
    let cut = match &copy {
        Some((destination, keys)) => {
            library
                .copy_cut(
                    &edition.edition_id,
                    destination,
                    keys.first().map(String::as_str),
                )
                .await?
        }
        None => None,
    };
    let played = copy
        .as_ref()
        .map(|(destination, keys)| (destination.as_str(), keys.as_slice()));
    let (duration, chapters) = timeline(
        library,
        edition,
        played,
        &languages,
        language.as_deref(),
        progress.as_ref(),
    )
    .await?;
    Ok(PlayedHere {
        tracks,
        progress,
        copy,
        cut,
        languages,
        language,
        duration,
        chapters,
    })
}

/// [`played_in`] for a route of the web API.
///
/// # Errors
///
/// A 500 when the library cannot be read.
pub(crate) async fn played_here(
    state: &AppState,
    library: &LibraryStore,
    user_id: i64,
    edition: &PlaybackEdition,
    asked: Option<&str>,
    route: &'static str,
) -> Result<PlayedHere, PlaybackError> {
    played_in(state, library, user_id, edition, asked, route)
        .await
        .map_err(|err| read_failed(route, &err))
}

/// Reads whether and what the caller may play of an edition, with their
/// own progress and bookmarks.
#[utoipa::path(
    get,
    path = "/api/library/editions/{id}/playback",
    params(("id" = String, Path, description = "Edition id (an `id` in a work's `editions`)."), ManifestQuery),
    responses(
        (status = 200, description = "What the caller may play, and where they are.", body = PlaybackManifestJson),
        (status = 400, description = "The language is not 2 or 3 lowercase letters.", body = ErrorMessage, example = json!({"error": "language must be 2 or 3 lowercase letters"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 404, description = "No such edition.", body = ErrorMessage, example = json!({"error": "edition 5d2c8e1a-7b3f-4a6e-9c0d-1e2f3a4b5c6d not found"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn get_edition_playback(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<ManifestQuery>,
) -> Result<Json<PlaybackManifestJson>, PlaybackError> {
    const ROUTE: &str = "GET /api/library/editions/{id}/playback";
    let asked = language_param(query.language)?;
    let user_id = listener(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let edition = edition_in_scope(&state, &library, &headers, &id, ROUTE).await?;
    let here = played_here(&state, &library, user_id, &edition, asked.as_deref(), ROUTE).await?;
    let bookmarks = library
        .list_bookmarks(user_id, &edition.edition_id)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?;
    let bookmarks = bookmarks_here(&library, &edition, &here, bookmarks)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?;
    let PlayedHere {
        tracks,
        progress,
        copy: _,
        cut: _,
        languages,
        language,
        duration,
        chapters,
    } = here;
    Ok(Json(PlaybackManifestJson {
        chapters,
        languages: languages.languages().to_vec(),
        language,
        playable: !tracks.is_empty(),
        duration_ms: duration.map(PlaybackMs::get),
        tracks,
        progress: progress.map(|progress| progress_json(progress, edition.work_id.clone())),
        bookmarks: bookmarks.into_iter().map(bookmark_json).collect(),
        edition_id: edition.edition_id,
        work_id: edition.work_id,
        title: edition.title,
    }))
}

/// `POST /api/playback/sessions` answer.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct SessionJson {
    /// The session's id, for its sync, close and track routes.
    #[schema(example = "7c9e6679-7425-40de-944b-e07fc1f90ae7")]
    session_id: String,
    /// The edition being played.
    #[schema(example = "5d2c8e1a-7b3f-4a6e-9c0d-1e2f3a4b5c6d")]
    edition_id: String,
    /// Its work.
    #[schema(example = "0b8f6a52-3c1d-4e2f-9a7b-6c5d4e3f2a1b")]
    work_id: Option<String>,
    /// Where to start, in milliseconds: the caller's stored position, or
    /// 0 for a first listen or an edition they had finished.
    #[schema(example = 754_000)]
    position_ms: u64,
    /// Runtime in milliseconds when known (see the manifest).
    #[schema(example = 41_400_000)]
    duration_ms: Option<u64>,
    /// The tracks in play order, each with the path to stream it from.
    tracks: Vec<TrackJson>,
    /// Seconds without a report after which the session stops streaming
    /// and the player opens a new one.
    #[schema(example = 86_400)]
    idle_secs: i64,
    /// The language the session plays, one of `languages`; null when there
    /// is no choice. Read the manifest with this `language`
    /// for the chapters it plays.
    #[schema(example = "es")]
    language: Option<String>,
    /// The languages a new session could play instead (see the
    /// manifest); empty when there is no choice.
    #[schema(example = json!(["en", "es"]))]
    languages: Vec<String>,
    /// Set when the caller's position was measured in another language:
    /// where it was, and whether `position_ms` is that place mapped by
    /// chapter or the start of the recording.
    #[serde(skip_serializing_if = "Option::is_none")]
    moved_from: Option<LanguageMoveJson>,
}

/// Where a session's listener was in another language.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct LanguageMoveJson {
    /// The language the stored position was measured in; null when it is
    /// unknown (recorded before languages were kept, on a default stream
    /// that names none), and the session then starts at the beginning.
    #[schema(example = "en")]
    language: Option<String>,
    /// The stored position, on that language's timeline.
    #[schema(example = 754_000)]
    position_ms: u64,
    /// True when `position_ms` of the session is the same point of the
    /// same chapter; false when the two languages' chapters could not be
    /// matched and the session starts at the beginning.
    #[schema(example = true)]
    mapped: bool,
}

/// Opens a play session for the caller.
#[utoipa::path(
    post,
    path = "/api/playback/sessions",
    request_body = OpenSessionBody,
    responses(
        (status = 200, description = "The session, its tracks and where to start.", body = SessionJson),
        (status = 400, description = "The edition id is empty or over 128 bytes, the language is not 2 or 3 lowercase letters, or `preferred_languages` holds more than 8 tags or one over 35 bytes.", body = ErrorMessage, example = json!({"error": "edition_id must be 1 to 128 bytes"})),
        (status = 413, description = "The body is over 4096 bytes.", body = ErrorMessage, example = json!({"error": "the body is at most 4096 bytes"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 404, description = "No such edition (`edition ... not found`), or no copy of it on this node that the caller may play (`not_playable`).", body = ErrorMessage, examples(("unknown" = (summary = "No such edition", value = json!({"error": "edition 5d2c8e1a-7b3f-4a6e-9c0d-1e2f3a4b5c6d not found"}))), ("not_playable" = (summary = "Nothing to play here", value = json!({"error": "not_playable"}))))),
        (status = 500, description = "The library could not be read or written.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
        (status = 503, description = "This node's storage could not be asked; retry (`unavailable`).", body = ErrorMessage, example = json!({"error": "unavailable"})),
    ),
)]
pub(crate) async fn post_session(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    BoundedJson(body): BoundedJson<OpenSessionBody, MAX_PLAYBACK_BODY_BYTES>,
) -> Result<Json<SessionJson>, PlaybackError> {
    const ROUTE: &str = "POST /api/playback/sessions";
    // The same check the fuzz target drives (`parse_open_session_request`).
    let open = checked(body.validate(), ROUTE)?;
    let user_id = listener(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let edition = edition_in_scope(&state, &library, &headers, &open.edition_id, ROUTE).await?;
    let not_playable = || refuse(StatusCode::NOT_FOUND, "not_playable");
    let unavailable = || refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
    let plan = plan_playback(&library, user_id, &edition.edition_id)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?
        .ok_or_else(not_playable)?;
    let destinations = owner_destinations(&state).await.map_err(|err| {
        tracing::warn!(error = %err, route = ROUTE, "no output destination to play from");
        unavailable()
    })?;
    let (destination, tracks) = playable_here(&plan, &destinations).ok_or_else(not_playable)?;
    let files_dir = state.config.read().await.paths().files_dir.clone();
    let this_node = load_or_create_node_identity(&files_dir).map_err(|err| {
        tracing::warn!(error = %err, route = ROUTE, "no node identity to play from");
        unavailable()
    })?;
    if let Some(work_id) = edition.work_id.as_deref() {
        // Start where the store says the patron stopped.
        crate::personal_sync::sync_before_play(&state, user_id, work_id).await;
    }
    let keys: Vec<String> = tracks.iter().map(|track| track.key.clone()).collect();
    let copy = Some((destination.id.as_str(), keys.as_slice()));
    let languages = CopyLanguages::read_plan(&library, &plan, &destination.id)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?;
    let stored = progress_in_copy(
        &library,
        user_id,
        &edition.edition_id,
        &destination.id,
        &keys,
        &languages,
    )
    .await
    .map_err(|err| read_failed(ROUTE, &err))?;
    let language = languages.choose(
        open.language.as_deref(),
        stored.as_ref().and_then(|p| p.language.as_deref()),
        &open.preferred_languages,
        edition.language.as_deref(),
    );
    let moved_from = language_move(
        &library,
        &edition,
        copy,
        &languages,
        stored.as_ref(),
        language.as_deref(),
    )
    .await
    .map_err(|err| read_failed(ROUTE, &err))?;
    // The language's own files, where the copy was written once per
    // language.
    let (tracks, digest) = plan
        .playing_in(&destination.id, language.as_deref())
        .ok_or_else(not_playable)?;
    let played = PlayedCopy {
        destination: &destination.id,
        key: tracks.first().map(|track| track.key.as_str()),
    };
    let session = library
        .open_playback_session(NewPlaybackSession {
            user_id,
            edition_id: &edition.edition_id,
            serving_node_id: &this_node.node_id,
            played,
            files_digest: digest,
            client_kind: open.player,
            client_name: &open.player_name,
            language: language.as_deref(),
            default_language: languages.default_language(),
            start: moved_from
                .as_ref()
                .map(|(_, _, mapped)| mapped.unwrap_or(PlaybackMs::ZERO)),
        })
        .await
        .map_err(|err| write_failed(ROUTE, &err))?;
    let progress = library
        .edition_progress(user_id, &edition.edition_id)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?;
    if let Some(progress) = &progress {
        library
            .publish_progress_event(
                ProgressEvent::Started,
                progress,
                edition.work_id.as_deref(),
                Some(&session.id),
                ChangeOrigin::Patron,
            )
            .await;
    }
    crate::live::poke(bookclerk_control_plane::LiveTopic::Playback);
    tracing::info!(session_id = %session.id, edition_id = %edition.edition_id, language = ?session.language, "opened a play session");
    let reported = progress
        .as_ref()
        .filter(|progress| language.is_none() || progress.language == language)
        .and_then(|progress| progress.duration);
    let duration = reported
        .or_else(|| {
            language
                .as_deref()
                .and_then(|language| languages.duration_ms(Some(language)))
                .and_then(PlaybackMs::new)
        })
        .or(edition.runtime);
    // A track has captions when its file was transcribed whole and plays
    // the stream that was transcribed (see `crate::captions`).
    let captioned =
        crate::captions::captioned_keys(&library, &edition.edition_id, &session.destination)
            .await
            .map_err(|err| read_failed(ROUTE, &err))?;
    let captioned: Vec<usize> = tracks
        .iter()
        .enumerate()
        .filter(|(index, track)| {
            captioned.contains(&track.key)
                && languages
                    .stream_for(*index, language.as_deref())
                    .is_none_or(|stream| stream.is_default)
        })
        .map(|(index, _)| index)
        .collect();
    Ok(Json(SessionJson {
        tracks: tracks_json(tracks, Some(&session.id), &captioned),
        session_id: session.id,
        edition_id: edition.edition_id,
        work_id: edition.work_id,
        position_ms: session.start_position.get(),
        duration_ms: duration.map(PlaybackMs::get),
        idle_secs: STREAM_IDLE_SECS,
        language,
        languages: languages.languages().to_vec(),
        moved_from: moved_from.map(|(language, position, mapped)| LanguageMoveJson {
            language,
            position_ms: position.get(),
            mapped: mapped.is_some(),
        }),
    }))
}

/// `POST /api/playback/sessions/{id}/sync` and `.../close` answer.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct SyncJson {
    /// The caller's progress after the report.
    progress: ProgressJson,
    /// True when this report is the one that reached the edition's end:
    /// the edition and its work are now finished for the caller.
    #[schema(example = false)]
    finished_now: bool,
}

/// The caller's own session `id`, or the 404 an unknown one gets (and
/// another person's, which reads the same).
///
/// # Errors
///
/// A 404 for a malformed, unknown or foreign id, a 500 when the library
/// cannot be read.
async fn own_session(
    library: &LibraryStore,
    user_id: i64,
    id: &str,
    route: &str,
) -> Result<PlaybackSession, PlaybackError> {
    let unknown = || refuse(StatusCode::NOT_FOUND, "unknown_session");
    let path = parse_track_path(id, "0").ok_or_else(unknown)?;
    library
        .playback_session(&path.session_id)
        .await
        .map_err(|err| read_failed(route, &err))?
        .filter(|session| session.user_id == user_id)
        .ok_or_else(unknown)
}

/// Records one report of a session.
///
/// # Errors
///
/// A 400 for a length out of range, a 404 for a session that is not the
/// caller's, a 409 `session_ended` for one already closed, a 500 when the
/// library cannot be read or written.
async fn report(
    state: &AppState,
    headers: &HeaderMap,
    id: &str,
    body: PlaybackSyncBody,
    close: bool,
    route: &str,
) -> Result<Json<SyncJson>, PlaybackError> {
    // The same check the fuzz target drives (`parse_playback_sync_request`).
    let sync = checked(body.validate(close), route)?;
    let user_id = listener(state, headers).await?;
    let library = state.library_snapshot().await;
    let session = own_session(&library, user_id, id, route).await?;
    let work_id = library
        .work_of_edition(&session.edition_id)
        .await
        .map_err(|err| read_failed(route, &err))?;
    let PlaybackChange {
        progress,
        became_finished,
    } = library
        .sync_playback_session(&session, work_id.as_deref(), &sync)
        .await
        .map_err(|err| write_failed(route, &err))?
        .ok_or_else(|| refuse(StatusCode::CONFLICT, "session_ended"))?;
    if close || became_finished {
        crate::live::poke(bookclerk_control_plane::LiveTopic::Playback);
    }
    if let Some(work_id) = work_id.as_deref() {
        if close || became_finished {
            // The store sync hears of it from the progress events.
            crate::personal_sync::drop_listening_sync(user_id, work_id);
        } else {
            crate::personal_sync::queue_listening_sync(state, user_id, work_id);
        }
    }
    Ok(Json(SyncJson {
        progress: progress_json(progress, work_id),
        finished_now: became_finished,
    }))
}

/// Reports where the caller is in a playing session.
///
/// Players report every few seconds while playing, and on pause and seek.
#[utoipa::path(
    post,
    path = "/api/playback/sessions/{id}/sync",
    params(("id" = String, Path, description = "Session id from `POST /api/playback/sessions`.")),
    request_body = PlaybackSyncBody,
    responses(
        (status = 200, description = "The caller's progress after the report.", body = SyncJson),
        (status = 400, description = "A length is past sixty days.", body = ErrorMessage, example = json!({"error": "position_ms must be at most 5184000000"})),
        (status = 413, description = "The body is over 1024 bytes.", body = ErrorMessage, example = json!({"error": "the body is at most 1024 bytes"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 404, description = "No such session of the caller's (`unknown_session`).", body = ErrorMessage, example = json!({"error": "unknown_session"})),
        (status = 409, description = "The session was already closed (`session_ended`); open a new one.", body = ErrorMessage, example = json!({"error": "session_ended"})),
        (status = 500, description = "The library could not be read or written.", body = ErrorMessage, example = json!({"error": "the listening state could not be written"})),
    ),
)]
pub(crate) async fn post_session_sync(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    BoundedJson(body): BoundedJson<PlaybackSyncBody, MAX_PLAYBACK_SYNC_BYTES>,
) -> Result<Json<SyncJson>, PlaybackError> {
    const ROUTE: &str = "POST /api/playback/sessions/{id}/sync";
    report(&state, &headers, &id, body, false, ROUTE).await
}

/// Sends a session's last report and ends it.
#[utoipa::path(
    post,
    path = "/api/playback/sessions/{id}/close",
    params(("id" = String, Path, description = "Session id from `POST /api/playback/sessions`.")),
    request_body = PlaybackSyncBody,
    responses(
        (status = 200, description = "The caller's progress after the report; the session is closed.", body = SyncJson),
        (status = 400, description = "A length is past sixty days.", body = ErrorMessage, example = json!({"error": "position_ms must be at most 5184000000"})),
        (status = 413, description = "The body is over 1024 bytes.", body = ErrorMessage, example = json!({"error": "the body is at most 1024 bytes"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 404, description = "No such session of the caller's (`unknown_session`).", body = ErrorMessage, example = json!({"error": "unknown_session"})),
        (status = 409, description = "The session was already closed (`session_ended`).", body = ErrorMessage, example = json!({"error": "session_ended"})),
        (status = 500, description = "The library could not be read or written.", body = ErrorMessage, example = json!({"error": "the listening state could not be written"})),
    ),
)]
pub(crate) async fn post_session_close(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    BoundedJson(body): BoundedJson<PlaybackSyncBody, MAX_PLAYBACK_SYNC_BYTES>,
) -> Result<Json<SyncJson>, PlaybackError> {
    const ROUTE: &str = "POST /api/playback/sessions/{id}/close";
    report(&state, &headers, &id, body, true, ROUTE).await
}

/// A track of a play session that may be streamed to the caller now.
pub(crate) struct StreamingTrack {
    /// The session.
    pub(crate) session: PlaybackSession,
    /// The session's tracks in play order.
    pub(crate) tracks: Vec<PlaybackTrack>,
    /// Which of `tracks` was asked for; always one of them.
    pub(crate) index: usize,
    /// The destination that holds the tracks' files.
    pub(crate) destination: OwnerDestination,
    /// The node's files directory.
    pub(crate) files_dir: std::path::PathBuf,
}

/// Checks that the caller may stream track `index` of session `id` now:
/// the session is theirs, open, recently reported and of this node, they
/// may still play the edition, and its files are the ones the session
/// listed. The track's audio and its captions are served behind this one
/// check.
///
/// # Errors
///
/// The answers `GET /api/playback/sessions/{id}/tracks/{index}` lists:
/// 403, 404 (`unknown_session`, `unknown_track`), 409 (`session_ended`),
/// 421 (`misdirected`), 500 and 503 (`unavailable`).
pub(crate) async fn streaming_track(
    state: &AppState,
    library: &LibraryStore,
    headers: &HeaderMap,
    id: &str,
    index: &str,
    route: &str,
) -> Result<StreamingTrack, PlaybackError> {
    let user_id = listener(state, headers).await?;
    let path = parse_track_path(id, index)
        .ok_or_else(|| refuse(StatusCode::NOT_FOUND, "unknown_track"))?;
    let session = own_session(library, user_id, &path.session_id, route).await?;
    let ended = || refuse(StatusCode::CONFLICT, "session_ended");
    let unavailable = || refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
    let idle = chrono::Utc::now().signed_duration_since(session.updated_at);
    if session.closed_at.is_some() || idle.num_seconds() > STREAM_IDLE_SECS {
        return Err(ended());
    }
    let files_dir = state.config.read().await.paths().files_dir.clone();
    let this_node = load_or_create_node_identity(&files_dir)
        .ok()
        .map(|identity| identity.node_id);
    if this_node.as_deref() != Some(session.serving_node_id.as_str()) {
        return Err(refuse(StatusCode::MISDIRECTED_REQUEST, "misdirected"));
    }
    // The person's scope and right to the edition, read afresh.
    match edition_in_scope(state, library, headers, &session.edition_id, route).await {
        Ok(_) => {}
        Err((StatusCode::NOT_FOUND, _)) => return Err(ended()),
        Err(other) => return Err(other),
    }
    let tracks = authorize_playback(
        library,
        user_id,
        &session.edition_id,
        &session.destination,
        &session.files_digest,
    )
    .await
    .map_err(|err| read_failed(route, &err))?
    .ok_or_else(ended)?;
    if path.index >= tracks.len() {
        return Err(refuse(StatusCode::NOT_FOUND, "unknown_track"));
    }
    let destination = owner_destinations(state)
        .await
        .map_err(|err| {
            tracing::warn!(session_id = %session.id, error = %err, "no output destination to play from");
            unavailable()
        })?
        .into_iter()
        .find(|destination| destination.id == session.destination)
        .ok_or_else(unavailable)?;
    Ok(StreamingTrack {
        session,
        tracks,
        index: path.index,
        destination,
        files_dir,
    })
}

/// Streams one track of a play session.
#[utoipa::path(
    get,
    path = "/api/playback/sessions/{id}/tracks/{index}",
    params(
        ("id" = String, Path, description = "Session id from `POST /api/playback/sessions`."),
        ("index" = u32, Path, description = "The track's `index` in the session's `tracks`."),
        ("Range" = Option<String>, Header, description = "One byte range (`bytes=A-B`, `bytes=A-` or `bytes=-N`); anything else reads the whole file."),
    ),
    responses(
        (status = 200, description = "The whole track.", content(
            (crate::openapi::BinaryBody = "audio/mp4"),
            (crate::openapi::BinaryBody = "audio/mpeg"),
            (crate::openapi::BinaryBody = "audio/aac"),
            (crate::openapi::BinaryBody = "audio/flac"),
            (crate::openapi::BinaryBody = "audio/ogg"),
            (crate::openapi::BinaryBody = "audio/wav"),
            (crate::openapi::BinaryBody = "audio/x-matroska"),
            (crate::openapi::BinaryBody = "audio/webm"),
            (crate::openapi::BinaryBody = "application/octet-stream"),
        )),
        (status = 206, description = "The requested byte range, with `Content-Range`.", content(
            (crate::openapi::BinaryBody = "audio/mp4"),
            (crate::openapi::BinaryBody = "audio/mpeg"),
            (crate::openapi::BinaryBody = "audio/aac"),
            (crate::openapi::BinaryBody = "audio/flac"),
            (crate::openapi::BinaryBody = "audio/ogg"),
            (crate::openapi::BinaryBody = "audio/wav"),
            (crate::openapi::BinaryBody = "audio/x-matroska"),
            (crate::openapi::BinaryBody = "audio/webm"),
            (crate::openapi::BinaryBody = "application/octet-stream"),
        )),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 404, description = "No such session of the caller's (`unknown_session`), or the index names no track of it (`unknown_track`).", body = ErrorMessage, example = json!({"error": "unknown_track"})),
        (status = 409, description = "The session no longer streams (`session_ended`): it was closed, sat a day without a report, the caller may no longer play the edition, or the edition's files changed. Open a new session.", body = ErrorMessage, example = json!({"error": "session_ended"})),
        (status = 416, description = "The range starts at or past the end of the file (`range_not_satisfiable`); `Content-Range` states the size.", body = ErrorMessage, example = json!({"error": "range_not_satisfiable"})),
        (status = 421, description = "Another node opened this session (`misdirected`).", body = ErrorMessage, example = json!({"error": "misdirected"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
        (status = 503, description = "Storage is unavailable; retry (`unavailable`).", body = ErrorMessage, example = json!({"error": "unavailable"})),
    ),
)]
pub(crate) async fn get_session_track(
    State(state): State<Arc<AppState>>,
    AxumPath((id, index)): AxumPath<(String, String)>,
    request: Request,
) -> Result<Response, PlaybackError> {
    const ROUTE: &str = "GET /api/playback/sessions/{id}/tracks/{index}";
    let headers = request.headers();
    let library = state.library_snapshot().await;
    let streaming = streaming_track(&state, &library, headers, &id, &index, ROUTE).await?;
    let StreamingTrack {
        session,
        tracks,
        index,
        destination,
        files_dir,
    } = &streaming;
    let Some(track) = tracks.get(*index) else {
        return Err(refuse(StatusCode::NOT_FOUND, "unknown_track"));
    };
    let path_index = *index;
    let content_type = track_content_type(track);
    let keys: Vec<String> = tracks.iter().map(|track| track.key.clone()).collect();
    let languages = CopyLanguages::read(&library, &session.edition_id, &session.destination, &keys)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?;
    let view = languages
        .stream_for(path_index, session.language.as_deref())
        .filter(|_| content_type == "audio/mp4");
    if let Some(stream) = view {
        let key = crate::stream_views::ViewKey {
            destination: &session.destination,
            key: &track.key,
            files_digest: &session.files_digest,
            track: stream.track_ref,
        };
        return Ok(serve_stream(files_dir, destination, key, headers, content_type).await);
    }
    Ok(serve_file(
        destination.backend.as_ref(),
        &track.key,
        headers.get(header::RANGE),
        content_type,
    )
    .await)
}

/// Serves the single-stream view `key` names of a track. When the view
/// cannot be built (no media worker, a file the worker refuses), the whole
/// file is served instead, which plays its default stream.
pub(crate) async fn serve_stream(
    files_dir: &std::path::Path,
    destination: &OwnerDestination,
    key: crate::stream_views::ViewKey<'_>,
    headers: &HeaderMap,
    content_type: HeaderValue,
) -> Response {
    use crate::stream_views::{serve_view, stored_size, view_of};
    let backend = destination.backend.as_ref();
    let size = match stored_size(backend, key.key).await {
        Ok(size) => size,
        Err(err) => {
            tracing::warn!(error = %err, "could not size a stored file");
            return refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable").into_response();
        }
    };
    match view_of(files_dir, backend, key, size).await {
        Ok(view) => {
            serve_view(
                backend,
                key.key,
                &view,
                headers.get(header::RANGE),
                content_type,
            )
            .await
        }
        Err(err) => {
            tracing::warn!(error = %err, track = key.track, "no stream view; serving the whole file");
            serve_file(backend, key.key, headers.get(header::RANGE), content_type).await
        }
    }
}

/// Query string of `GET /api/playback/progress`.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[doc(hidden)]
pub struct ProgressQuery {
    /// Rows per page: 1 to 100, default 20.
    #[param(example = 20)]
    limit: Option<u64>,
    /// `next_cursor` of the page before.
    cursor: Option<String>,
    /// True also lists editions the caller finished; default false
    /// (Continue listening).
    #[param(example = false)]
    include_finished: Option<bool>,
}

/// `GET /api/playback/progress` answer.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct ProgressPage {
    /// The caller's progress rows, most recently played first. Editions
    /// their patron scope no longer shows are left out, so a page can be
    /// shorter than `limit` with more to come.
    items: Vec<ProgressJson>,
    /// Cursor of the next page; absent on the last.
    #[schema(example = "MjAyNi0xMS0xOVQwOTowMjo0MSswMDowMHw1ZDJj")]
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

/// Lists the caller's progress, most recently played first.
#[utoipa::path(
    get,
    path = "/api/playback/progress",
    params(ProgressQuery),
    responses(
        (status = 200, description = "A page of the caller's progress.", body = ProgressPage),
        (status = 400, description = "The cursor is not one this route returned.", body = ErrorMessage, example = json!({"error": "invalid page cursor"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn list_progress(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<ProgressQuery>,
) -> Result<Json<ProgressPage>, PlaybackError> {
    const ROUTE: &str = "GET /api/playback/progress";
    let user_id = listener(&state, &headers).await?;
    let after = match query.cursor.as_deref() {
        Some(token) => Some(
            parse_progress_cursor(token)
                .ok_or_else(|| refuse(StatusCode::BAD_REQUEST, "invalid page cursor"))?,
        ),
        None => None,
    };
    let limit = query
        .limit
        .unwrap_or(DEFAULT_PROGRESS_LIMIT)
        .clamp(1, MAX_PROGRESS_LIMIT);
    let library = state.library_snapshot().await;
    let scope = caller_scope(&state, &library, &headers, ROUTE).await?;
    let (rows, next) = library
        .list_edition_progress(
            user_id,
            query.include_finished.unwrap_or(false),
            after.as_ref(),
            limit,
        )
        .await
        .map_err(|err| read_failed(ROUTE, &err))?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let work_id = library
            .work_of_edition(&row.edition_id)
            .await
            .map_err(|err| read_failed(ROUTE, &err))?;
        let shown = match (&work_id, scope.as_ref()) {
            (_, None) => true,
            (Some(work_id), Some(scope)) => library
                .work_in_scope(work_id, scope)
                .await
                .map_err(|err| read_failed(ROUTE, &err))?,
            (None, Some(_)) => false,
        };
        if shown {
            items.push(progress_json(row, work_id));
        }
    }
    Ok(Json(ProgressPage {
        items,
        next_cursor: next.as_ref().map(progress_cursor_token),
    }))
}

/// A body the library's playback parsers checked, or the 400 (for what
/// the body says) or 500 it is refused with.
pub(crate) fn checked<T>(
    checked: Result<T, LibraryError>,
    route: &str,
) -> Result<T, PlaybackError> {
    match checked {
        Ok(value) => Ok(value),
        Err(LibraryError::Invalid(message)) => Err(refuse(StatusCode::BAD_REQUEST, message)),
        Err(err) => Err(write_failed(route, &err)),
    }
}

/// Sets the caller's progress in an edition outright: Mark finished,
/// Start over, or a place chosen with no session open.
#[utoipa::path(
    put,
    path = "/api/playback/progress/{edition_id}",
    params(("edition_id" = String, Path, description = "Edition id.")),
    request_body = ProgressEditBody,
    responses(
        (status = 200, description = "The caller's progress after the change.", body = SyncJson),
        (status = 400, description = "A length is past sixty days.", body = ErrorMessage, example = json!({"error": "position_ms must be at most 5184000000"})),
        (status = 413, description = "The body is over 4096 bytes.", body = ErrorMessage, example = json!({"error": "the body is at most 4096 bytes"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 404, description = "No such edition.", body = ErrorMessage, example = json!({"error": "edition 5d2c8e1a-7b3f-4a6e-9c0d-1e2f3a4b5c6d not found"})),
        (status = 500, description = "The library could not be read or written.", body = ErrorMessage, example = json!({"error": "the listening state could not be written"})),
    ),
)]
pub(crate) async fn put_progress(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(edition_id): AxumPath<String>,
    BoundedJson(body): BoundedJson<ProgressEditBody, MAX_PLAYBACK_BODY_BYTES>,
) -> Result<Json<SyncJson>, PlaybackError> {
    const ROUTE: &str = "PUT /api/playback/progress/{edition_id}";
    // The same check the fuzz target drives (`parse_progress_edit_request`).
    let edit = checked(body.validate(), ROUTE)?;
    let user_id = listener(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let edition = edition_in_scope(&state, &library, &headers, &edition_id, ROUTE).await?;
    let PlaybackChange {
        progress,
        became_finished,
    } = store_progress(
        &state,
        &library,
        user_id,
        &edition.edition_id,
        edition.work_id.as_deref(),
        &edit,
        None,
    )
    .await
    .map_err(|err| write_failed(ROUTE, &err))?;
    crate::live::poke(bookclerk_control_plane::LiveTopic::Playback);
    Ok(Json(SyncJson {
        progress: progress_json(progress, edition.work_id),
        finished_now: became_finished,
    }))
}

/// Forgets the caller's progress in an edition. The work's finished flag
/// is left as it is.
#[utoipa::path(
    delete,
    path = "/api/playback/progress/{edition_id}",
    params(("edition_id" = String, Path, description = "Edition id.")),
    responses(
        (status = 204, description = "The caller has no progress in the edition now."),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 500, description = "The library could not be written.", body = ErrorMessage, example = json!({"error": "the listening state could not be written"})),
    ),
)]
pub(crate) async fn delete_progress(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(edition_id): AxumPath<String>,
) -> Result<StatusCode, PlaybackError> {
    const ROUTE: &str = "DELETE /api/playback/progress/{edition_id}";
    let user_id = listener(&state, &headers).await?;
    let library = state.library_snapshot().await;
    // The caller's own row, by its key: nothing of the edition is shown,
    // so a row for an edition since hidden can still be removed.
    library
        .delete_edition_progress(user_id, &edition_id)
        .await
        .map_err(|err| write_failed(ROUTE, &err))?;
    crate::live::poke(bookclerk_control_plane::LiveTopic::Playback);
    Ok(StatusCode::NO_CONTENT)
}

/// `GET /api/library/editions/{id}/bookmarks` answer.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct BookmarksJson {
    /// The caller's bookmarks in the edition, in timeline order, less
    /// those with no counterpart in the language listed.
    bookmarks: Vec<BookmarkJson>,
}

/// Lists the caller's bookmarks in an edition.
#[utoipa::path(
    get,
    path = "/api/library/editions/{id}/bookmarks",
    params(("id" = String, Path, description = "Edition id."), ManifestQuery),
    responses(
        (status = 200, description = "The caller's bookmarks, in timeline order.", body = BookmarksJson),
        (status = 400, description = "The language is not 2 or 3 lowercase letters.", body = ErrorMessage, example = json!({"error": "language must be 2 or 3 lowercase letters"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 404, description = "No such edition.", body = ErrorMessage, example = json!({"error": "edition 5d2c8e1a-7b3f-4a6e-9c0d-1e2f3a4b5c6d not found"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
    ),
)]
pub(crate) async fn list_edition_bookmarks(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<ManifestQuery>,
) -> Result<Json<BookmarksJson>, PlaybackError> {
    const ROUTE: &str = "GET /api/library/editions/{id}/bookmarks";
    let asked = language_param(query.language)?;
    let user_id = listener(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let edition = edition_in_scope(&state, &library, &headers, &id, ROUTE).await?;
    let bookmarks = library
        .list_bookmarks(user_id, &edition.edition_id)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?;
    let bookmarks = if bookmarks.is_empty() {
        Vec::new()
    } else {
        let here =
            played_here(&state, &library, user_id, &edition, asked.as_deref(), ROUTE).await?;
        bookmarks_here(&library, &edition, &here, bookmarks)
            .await
            .map_err(|err| read_failed(ROUTE, &err))?
    };
    Ok(Json(BookmarksJson {
        bookmarks: bookmarks.into_iter().map(bookmark_json).collect(),
    }))
}

/// Adds a bookmark of the caller's in an edition.
#[utoipa::path(
    post,
    path = "/api/library/editions/{id}/bookmarks",
    params(("id" = String, Path, description = "Edition id.")),
    request_body = NewBookmarkBody,
    responses(
        (status = 200, description = "The new bookmark.", body = BookmarkJson),
        (status = 400, description = "The position is past sixty days, the title is too long or has control characters, or the language is not 2 or 3 lowercase letters.", body = ErrorMessage, example = json!({"error": "title must be at most 200 bytes"})),
        (status = 413, description = "The body is over 4096 bytes.", body = ErrorMessage, example = json!({"error": "the body is at most 4096 bytes"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 404, description = "No such edition.", body = ErrorMessage, example = json!({"error": "edition 5d2c8e1a-7b3f-4a6e-9c0d-1e2f3a4b5c6d not found"})),
        (status = 409, description = "The caller already keeps 200 bookmarks in the edition.", body = ErrorMessage, example = json!({"error": "an edition takes at most 200 bookmarks"})),
        (status = 500, description = "The library could not be read or written.", body = ErrorMessage, example = json!({"error": "the listening state could not be written"})),
    ),
)]
pub(crate) async fn post_edition_bookmark(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    BoundedJson(body): BoundedJson<NewBookmarkBody, MAX_PLAYBACK_BODY_BYTES>,
) -> Result<Json<BookmarkJson>, PlaybackError> {
    const ROUTE: &str = "POST /api/library/editions/{id}/bookmarks";
    // The same check the fuzz target drives (`parse_new_bookmark_request`).
    let new = checked(body.validate(), ROUTE)?;
    let user_id = listener(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let edition = edition_in_scope(&state, &library, &headers, &id, ROUTE).await?;
    let asked = new.language.as_deref();
    let here = heard_here(
        &state,
        &library,
        user_id,
        &edition,
        asked,
        PlayerKind::Web,
        ROUTE,
    )
    .await
    .map_err(|err| read_failed(ROUTE, &err))?;
    let place = BookmarkPlace {
        position: new.position,
        language: language_to_store(&here, asked),
    };
    let bookmark = library
        .add_bookmark(user_id, &edition.edition_id, place, &new.title)
        .await
        .map_err(|err| write_failed(ROUTE, &err))?
        .ok_or_else(|| {
            refuse(
                StatusCode::CONFLICT,
                format!(
                    "an edition takes at most {} bookmarks",
                    bookclerk_library::MAX_BOOKMARKS_PER_EDITION
                ),
            )
        })?;
    crate::live::poke(bookclerk_control_plane::LiveTopic::Playback);
    Ok(Json(bookmark_json(PlacedBookmark::as_made(bookmark))))
}

/// The 404 a bookmark that is not the caller's gets.
fn no_bookmark() -> PlaybackError {
    refuse(StatusCode::NOT_FOUND, "unknown_bookmark")
}

/// Changes one of the caller's bookmarks. The answer's place is on the
/// timeline of the language the caller plays, or where the bookmark was
/// made when it has no counterpart there.
#[utoipa::path(
    put,
    path = "/api/playback/bookmarks/{id}",
    params(("id" = String, Path, description = "Bookmark id.")),
    request_body = BookmarkEditBody,
    responses(
        (status = 200, description = "The bookmark after the change.", body = BookmarkJson),
        (status = 400, description = "The position is past sixty days, the title is too long or has control characters, or the language is not 2 or 3 lowercase letters.", body = ErrorMessage, example = json!({"error": "title must be at most 200 bytes"})),
        (status = 413, description = "The body is over 4096 bytes.", body = ErrorMessage, example = json!({"error": "the body is at most 4096 bytes"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 404, description = "No such bookmark of the caller's (`unknown_bookmark`).", body = ErrorMessage, example = json!({"error": "unknown_bookmark"})),
        (status = 500, description = "The library could not be written.", body = ErrorMessage, example = json!({"error": "the listening state could not be written"})),
    ),
)]
pub(crate) async fn put_bookmark(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    BoundedJson(body): BoundedJson<BookmarkEditBody, MAX_PLAYBACK_BODY_BYTES>,
) -> Result<Json<BookmarkJson>, PlaybackError> {
    const ROUTE: &str = "PUT /api/playback/bookmarks/{id}";
    // The same check the fuzz target drives (`parse_bookmark_edit_request`).
    let edit = checked(body.validate(), ROUTE)?;
    let user_id = listener(&state, &headers).await?;
    let path = parse_track_path(&id, "0").ok_or_else(no_bookmark)?;
    let library = state.library_snapshot().await;
    let edition_id = library
        .bookmark(&path.session_id)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?
        .filter(|bookmark| bookmark.user_id == user_id)
        .ok_or_else(no_bookmark)?
        .edition_id;
    let edition = library
        .playback_edition(&edition_id)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?
        .ok_or_else(no_bookmark)?;
    let asked = edit.language.as_deref();
    let here = heard_here(
        &state,
        &library,
        user_id,
        &edition,
        asked,
        PlayerKind::Web,
        ROUTE,
    )
    .await
    .map_err(|err| read_failed(ROUTE, &err))?;
    let place = edit.position.map(|position| BookmarkPlace {
        position,
        language: language_to_store(&here, asked),
    });
    let bookmark = library
        .edit_bookmark(user_id, &path.session_id, place, edit.title.as_deref())
        .await
        .map_err(|err| write_failed(ROUTE, &err))?
        .ok_or_else(no_bookmark)?;
    crate::live::poke(bookclerk_control_plane::LiveTopic::Playback);
    let placed = bookmarks_here(&library, &edition, &here, vec![bookmark.clone()])
        .await
        .map_err(|err| read_failed(ROUTE, &err))?
        .pop()
        .unwrap_or_else(|| PlacedBookmark::as_made(bookmark));
    Ok(Json(bookmark_json(placed)))
}

/// Removes one of the caller's bookmarks.
#[utoipa::path(
    delete,
    path = "/api/playback/bookmarks/{id}",
    params(("id" = String, Path, description = "Bookmark id.")),
    responses(
        (status = 204, description = "The bookmark is gone."),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 404, description = "No such bookmark of the caller's (`unknown_bookmark`).", body = ErrorMessage, example = json!({"error": "unknown_bookmark"})),
        (status = 500, description = "The library could not be written.", body = ErrorMessage, example = json!({"error": "the listening state could not be written"})),
    ),
)]
pub(crate) async fn delete_bookmark(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> Result<StatusCode, PlaybackError> {
    const ROUTE: &str = "DELETE /api/playback/bookmarks/{id}";
    let user_id = listener(&state, &headers).await?;
    let path = parse_track_path(&id, "0").ok_or_else(no_bookmark)?;
    let library = state.library_snapshot().await;
    if !library
        .delete_bookmark(user_id, &path.session_id)
        .await
        .map_err(|err| write_failed(ROUTE, &err))?
    {
        return Err(no_bookmark());
    }
    crate::live::poke(bookclerk_control_plane::LiveTopic::Playback);
    Ok(StatusCode::NO_CONTENT)
}
