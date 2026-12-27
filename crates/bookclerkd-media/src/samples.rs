//! Book samples: a few minutes of a book to hear from its details, which
//! never count as listening (`docs/adr/book-samples.md`).
//!
//! | Route | What it does |
//! |---|---|
//! | `GET /api/library/editions/{id}/sample?format=` | A sample cut from an edition this node holds |
//! | `POST /api/discover/title-sample` | Which sample a title's details can play (the held edition's path when this node can cut one, else a storefront's, else none) and the formats it is offered in |
//! | `GET /api/samples/{token}?format=` | That storefront sample's audio |
//!
//! - **Never listening.** No route here opens a play session, writes
//!   progress, or publishes an event, so a sample moves no position, marks
//!   nothing finished and feeds nothing Discover learns taste from. A copy
//!   in several languages is sampled in the language the listener's
//!   position is in; nothing else of it is read.
//! - **The player's format.** Both kinds of sample are cut and encoded by
//!   the media worker ([`bookclerk_media::MediaPool::stream_sample`]),
//!   jailed to no path and no network, in the format the request's
//!   `format` names ([`bookclerk_media::SampleCodec`]: Opus, AAC or MP3,
//!   MP3 when none is named). The title-sample route lists them in the
//!   order to prefer, each with the `Content-Type` a player tests with
//!   `canPlayType`, as an image offers sources. Opus and AAC come in MP4
//!   with the index in front: a browser reads the end of an Ogg or ADTS
//!   file before it plays any of it, and the end of a sample being cut
//!   arrives last. A sample keeps the source's
//!   channels (up to stereo) and about its bit rate. The bytes served are
//!   never the stored file's or the store's own bytes.
//! - **Own samples.** An edition's sample starts at its second chapter when
//!   its first is shorter than `OPENING_MAX_MS` (opening credits, a
//!   store's announcement), else at its start, and runs
//!   [`SAMPLE_LENGTH_MS`]. Anyone who may see the edition may hear it, as
//!   with streaming; the worker reads the file from the destination one
//!   block at a time. A file with a stream per language is cut from the
//!   stream a player opens it in, through its single-stream view
//!   ([`crate::stream_views`]).
//! - **Store samples.** A storefront declares a sample on its catalog
//!   record (`CatalogHit.sampleUrl`). The title-sample route asks the
//!   stores that list a title, signs the URL into a same-origin path with
//!   this node's own key (as cover paths are signed), and only a path this
//!   node issued is fetched. The first `mediaDownload` plugin downloads it with
//!   `media = audio` (public `https` hosts only, at most
//!   [`bookclerk_plugin_abi::MAX_AUDIO_BYTES`]); the host makes no request
//!   of its own. The plugin streams the body into the host, and the worker
//!   reads it as it arrives ([`Downloading`]), so the cut starts before the
//!   download ends. A store sample is cut to at most
//!   [`bookclerk_media::pcm_wire::MAX_SAMPLE_MS`].
//! - **Streaming.** A sample not yet kept is answered as the worker
//!   encodes it ([`bookclerk_media::MediaPool::stream_sample`]): the
//!   response starts with the first encoded bytes, so a player starts
//!   within a second instead of waiting for the whole cut. The cut runs to
//!   its end and is kept even when the listener leaves early.
//! - **Size up front.** When the source states its duration, the sample's
//!   size is known before it is encoded ([`bookclerk_media::SampleLayout`]:
//!   a constant bit rate whose frames all have one length, and an exact
//!   frame count). A live answer then carries `Content-Length` and takes
//!   `Range`; requests for the same sample meanwhile share the cut, and a
//!   range is answered as soon as its bytes are encoded.
//! - **Cache.** Encoded samples are kept in `cache/samples/`, named by a
//!   digest of what they were cut from (for an edition, the files the
//!   playback plan lists) and their format, so a changed file gets a new
//!   sample. The least
//!   recently served are removed once the folder passes
//!   `CACHE_BUDGET_BYTES`.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_control_plane::plan_playback;
use bookclerk_cover::token::is_coverable;
use bookclerk_integrations::MediaBodyEvent;
use bookclerk_library::{AudioStream, PlayedCopy};
use bookclerk_media::SampleCodec;
use bookclerk_node_proto::{parse_copy_range, CopyRange};
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::read_failed;
use crate::node_api::uploads::owner_destinations;
use crate::playback::{edition_in_scope, listener, playable_here};
use crate::playback_languages::{chapters_in, CopyLanguages};

pub use bookclerkd_core::samples::*;

/// A sample as a response: whole, or the one byte range a `Range` header
/// asks for. A kept sample is answered from its bytes; a live one as its
/// bytes are encoded, with the size its source stated, so a player seeks
/// in it while the cut runs (a range waits only for its own bytes). A live
/// sample whose source stated no duration has no size until it is kept: it
/// is answered whole, without `Content-Length`, and ignores `Range`.
#[doc(hidden)]
pub fn sample_response(
    body: SampleBody,
    range: Option<&HeaderValue>,
    codec: SampleCodec,
    cache: &'static str,
) -> Response {
    let content_type = body.content_type(codec);
    let (size, live) = match body {
        SampleBody::Whole(bytes) => (u64::try_from(bytes.len()).unwrap_or(u64::MAX), Ok(bytes)),
        SampleBody::Live(live) => match live.byte_len() {
            Some(size) => (size, Err(live)),
            None => {
                let mut response = Response::new(Body::from_stream(live.read(0, None)));
                sample_headers(response.headers_mut(), content_type, cache, None);
                return response;
            }
        },
    };
    let range = range
        .and_then(|value| value.to_str().ok())
        .map_or(CopyRange::Whole, |value| parse_copy_range(value, size));
    let (status, offset, length) = match range {
        CopyRange::Whole => (StatusCode::OK, 0, size),
        CopyRange::Part { offset, length } => (StatusCode::PARTIAL_CONTENT, offset, length),
        CopyRange::Unsatisfiable => {
            let mut response =
                refuse(StatusCode::RANGE_NOT_SATISFIABLE, "range_not_satisfiable").into_response();
            if let Ok(value) = HeaderValue::from_str(&format!("bytes */{size}")) {
                response.headers_mut().insert(header::CONTENT_RANGE, value);
            }
            return response;
        }
    };
    let body = match live {
        Ok(bytes) => Body::from(
            usize::try_from(offset)
                .ok()
                .zip(usize::try_from(length).ok())
                .and_then(|(from, len)| bytes.get(from..from.checked_add(len)?))
                .map(<[u8]>::to_vec)
                .unwrap_or_default(),
        ),
        Err(live) => Body::from_stream(live.read(offset, Some(length))),
    };
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    sample_headers(headers, content_type, cache, Some(length));
    if status == StatusCode::PARTIAL_CONTENT {
        let last = offset + length.saturating_sub(1);
        if let Ok(value) = HeaderValue::from_str(&format!("bytes {offset}-{last}/{size}")) {
            headers.insert(header::CONTENT_RANGE, value);
        }
    }
    response
}

/// The headers of a sample answer: `content_type`, `cache`, and, with a
/// `length`, the body's size and byte ranges.
fn sample_headers(
    headers: &mut HeaderMap,
    content_type: &'static str,
    cache: &'static str,
    length: Option<u64>,
) {
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    if let Some(length) = length {
        headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    }
}

/// The query of a sample route: the format to encode it in.
#[derive(Debug, Default, Deserialize, utoipa::IntoParams)]
#[into_params(parameter_in = Query)]
#[doc(hidden)]
pub struct SampleFormatQuery {
    /// `opus`, `aac` or `mp3` (the default): one of the `formats` the
    /// title-sample route offers.
    #[param(example = "opus")]
    format: Option<String>,
}

impl SampleFormatQuery {
    /// The format asked for.
    ///
    /// # Errors
    ///
    /// `400 unknown_format` for a name no sample is encoded in.
    fn codec(&self) -> Result<SampleCodec, SampleError> {
        match self.format.as_deref() {
            None => Ok(SampleCodec::Mp3),
            Some(name) => SampleCodec::from_name(name)
                .ok_or_else(|| refuse(StatusCode::BAD_REQUEST, "unknown_format")),
        }
    }
}

/// Plays a few minutes of an edition this node holds.
#[utoipa::path(
    get,
    path = "/api/library/editions/{id}/sample",
    params(
        ("id" = String, Path, description = "Edition id (an `id` in a work's `editions`)."),
        SampleFormatQuery,
        ("Range" = Option<String>, Header, description = "One byte range (`bytes=A-B`, `bytes=A-` or `bytes=-N`) of the sample; anything else reads the whole sample. A range of a sample still being cut is answered as soon as its bytes are encoded; one whose source states no duration has no size yet and is always read whole."),
    ),
    responses(
        (status = 200, description = "The sample in the format asked for, at the source's channels and about its bit rate: five minutes or the rest of the first file. A sample not kept yet streams as the media worker encodes it, with the `Content-Length` its source's duration states (without one, and always in MP3, when the source states none).", content((crate::openapi::BinaryBody = "audio/mp4"), (crate::openapi::BinaryBody = "audio/mpeg"))),
        (status = 206, description = "The requested byte range, with `Content-Range`.", content((crate::openapi::BinaryBody = "audio/mp4"), (crate::openapi::BinaryBody = "audio/mpeg"))),
        (status = 400, description = "`format` names no format a sample is encoded in (`unknown_format`).", body = ErrorMessage, example = json!({"error": "unknown_format"})),
        (status = 401, description = "The session ended.", body = ErrorMessage, example = json!({"error": "sign in again"})),
        (status = 403, description = "The session has no library user.", body = ErrorMessage, example = json!({"error": "this session has no library user to keep listening state for"})),
        (status = 404, description = "No such edition (`edition … not found`), or this node holds none of its audio (`no_sample`).", body = ErrorMessage, example = json!({"error": "no_sample"})),
        (status = 416, description = "The range starts at or past the end of the sample (`range_not_satisfiable`); `Content-Range` states the size.", body = ErrorMessage, example = json!({"error": "range_not_satisfiable"})),
        (status = 422, description = "The edition's audio could not be decoded (`no_sample`).", body = ErrorMessage, example = json!({"error": "no_sample"})),
        (status = 500, description = "The library could not be read.", body = ErrorMessage, example = json!({"error": "the library could not be read"})),
        (status = 503, description = "No confined media worker or storage is available; retry (`unavailable`).", body = ErrorMessage, example = json!({"error": "unavailable"})),
    ),
)]
pub(crate) async fn get_edition_sample(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(query): Query<SampleFormatQuery>,
) -> Result<Response, SampleError> {
    const ROUTE: &str = "GET /api/library/editions/{id}/sample";
    let codec = query.codec()?;
    let user_id = listener(&state, &headers).await?;
    let library = state.library_snapshot().await;
    let edition = edition_in_scope(&state, &library, &headers, &id, ROUTE).await?;
    let no_sample = || refuse(StatusCode::NOT_FOUND, "no_sample");
    let plan = plan_playback(&library, user_id, &edition.edition_id)
        .await
        .map_err(|err| read_failed(ROUTE, &err))?
        .ok_or_else(no_sample)?;
    let destinations = owner_destinations(&state).await.map_err(|err| {
        tracing::warn!(error = %err, route = ROUTE, "no output destination to sample from");
        refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
    })?;
    let (destination_id, keys) = {
        let (destination, tracks) = playable_here(&plan, &destinations).ok_or_else(no_sample)?;
        let keys: Vec<String> = tracks.iter().map(|track| track.key.clone()).collect();
        (destination.id.clone(), keys)
    };
    let track_key = keys.first().cloned().ok_or_else(no_sample)?;
    let failed = |err: bookclerk_library::LibraryError| read_failed(ROUTE, &err);
    let files = library
        .edition_audio_files(&edition.edition_id)
        .await
        .map_err(failed)?;
    // A copy in several languages is sampled in the language a player
    // opens it in: the one the listener's position is in, else the
    // edition's own, else the default one's.
    let languages = CopyLanguages::of_plan(&files, &plan, &destination_id);
    let progress = if languages.languages().is_empty() {
        None
    } else {
        let played = PlayedCopy {
            destination: &destination_id,
            key: Some(&track_key),
        };
        library
            .edition_progress_on(user_id, &edition.edition_id, played)
            .await
            .map_err(failed)?
    };
    let language = languages.choose(
        None,
        progress.as_ref().and_then(|p| p.language.as_deref()),
        &[],
        edition.language.as_deref(),
    );
    // That language's own files, where the copy was written once per
    // language.
    let (tracks, digest) = plan
        .playing_in(&destination_id, language.as_deref())
        .ok_or_else(no_sample)?;
    let digest = digest.to_owned();
    let keys: Vec<String> = tracks.iter().map(|track| track.key.clone()).collect();
    let track_key = keys.first().cloned().ok_or_else(no_sample)?;
    let copy = SampledCopy {
        library: &library,
        edition: &edition,
        destination: &destination_id,
        keys: &keys,
        languages: &languages,
    };
    // What the cut depends on names it in the cache; the media type, so a
    // format laid in another container is cut again.
    let cache_key = |start_ms: u64, track: Option<u32>| {
        format!(
            "edition\n{}\n{destination_id}\n{digest}\n{track_key}\n{start_ms}\n{SAMPLE_LENGTH_MS}\n{}{}",
            edition.edition_id,
            codec.content_type(),
            track
                .map(|track| format!("\ntrack {track}"))
                .unwrap_or_default(),
        )
    };
    // The stream to cut from, read through its single-stream view. A file
    // of one stream, or of a container without views, is read whole; so is
    // one whose stream the worker cannot decode, for the first it can.
    let viewed = languages
        .view_for(0, language.as_deref())
        .filter(|stream| decodable(stream));
    if let Some(stream) = viewed {
        let start_ms = copy
            .start_ms(language.as_deref(), stream.duration_ms)
            .await
            .map_err(failed)?;
        let files_dir = state.config.read().await.paths().files_dir.clone();
        let stored = stored_file(&state, &destination_id, &track_key).await?;
        let view = StoredView {
            files_dir,
            destination: destination_id.clone(),
            files_digest: digest.clone(),
            track: stream.track_ref,
        };
        let cut = state
            .samples
            .sample(&cache_key(start_ms, Some(stream.track_ref)), || {
                cut_view(stored, view, start_ms, codec)
            })
            .await;
        match cut {
            Ok(body) => {
                return Ok(sample_response(
                    body,
                    headers.get(header::RANGE),
                    codec,
                    EDITION_CACHE_CONTROL,
                ))
            }
            // As playback does, for whatever reason the view is missing.
            Err(failure) => tracing::warn!(
                ?failure,
                track = stream.track_ref,
                "no sample through the stream view; sampling the whole file"
            ),
        }
    }
    // The worker picks the stream of a whole file itself, the first it can
    // decode: the sample starts by that one's chapters.
    let file = files
        .iter()
        .find(|file| file.destination == destination_id && file.storage_key == track_key);
    let decoded = file.and_then(|file| worker_stream(&file.streams));
    let playing = if languages.languages().is_empty() || languages.written_per_language() {
        language.as_deref()
    } else {
        decoded.and_then(|stream| stream.language.as_deref())
    };
    let own_ms = decoded
        .and_then(|stream| stream.duration_ms)
        // Another stream's running time is no stand-in.
        .or_else(|| {
            file.filter(|file| file.streams.len() <= 1)
                .and_then(|file| file.duration_ms())
        });
    let start_ms = copy.start_ms(playing, own_ms).await.map_err(failed)?;
    let stored = stored_file(&state, &destination_id, &track_key).await?;
    let body = state
        .samples
        .sample(&cache_key(start_ms, None), || {
            cut_whole(stored, start_ms, codec)
        })
        .await
        .map_err(|failure| failure.answer(ROUTE))?;
    Ok(sample_response(
        body,
        headers.get(header::RANGE),
        codec,
        EDITION_CACHE_CONTROL,
    ))
}

/// The copy of an edition a sample is cut from.
struct SampledCopy<'a> {
    /// The library.
    library: &'a bookclerk_library::LibraryStore,
    /// The edition.
    edition: &'a bookclerk_library::PlaybackEdition,
    /// The destination holding the copy.
    destination: &'a str,
    /// The copy's audio files, in play order.
    keys: &'a [String],
    /// The languages its files offer.
    languages: &'a CopyLanguages,
}

impl SampledCopy<'_> {
    /// Where a sample of the stream in `language` starts, in milliseconds.
    ///
    /// Chapter starts are on the copy's timeline, which is the first
    /// file's only when there is one file. The chapters are the ones the
    /// player shows for this same copy and language: the edition's list, or
    /// the copy's own when its running time is off the list's timeline. A
    /// copy off the timeline with no chapters of its own starts at zero.
    ///
    /// # Arguments
    ///
    /// * `language` - The stream's language; `None` for the copy's default.
    /// * `own_ms` - The stream's running time, when known.
    ///
    /// # Errors
    ///
    /// The library's read error.
    async fn start_ms(
        &self,
        language: Option<&str>,
        own_ms: Option<u64>,
    ) -> Result<u64, bookclerk_library::LibraryError> {
        if self.keys.len() != 1 {
            return Ok(0);
        }
        let starts = chapters_in(
            self.library,
            &self.edition.edition_id,
            Some((self.destination, self.keys)),
            &self.languages.chapter_language(language, self.edition),
            language,
        )
        .await?
        .filter(|found| on_copy_timeline(found.runtime_ms, own_ms))
        .map(|found| top_level_starts(found.list.chapters()))
        .unwrap_or_default();
        Ok(sample_start(&starts))
    }
}

/// The file `key` on this library's destination `id`, to read from.
///
/// # Errors
///
/// 503 when the destinations cannot be opened, 404 when `id` is not one.
async fn stored_file(state: &AppState, id: &str, key: &str) -> Result<StoredFile, SampleError> {
    let destinations = owner_destinations(state).await.map_err(|err| {
        tracing::warn!(error = %err, "no output destination to sample from");
        refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
    })?;
    destinations
        .into_iter()
        .find(|destination| destination.id == id)
        .map(|destination| StoredFile {
            backend: destination.backend,
            key: key.to_owned(),
        })
        .ok_or_else(|| refuse(StatusCode::NOT_FOUND, "no_sample"))
}

/// Which single-stream view of a stored file to read
/// ([`crate::stream_views`]).
struct StoredView {
    /// `$BOOKCLERK_FILES_DIR`, which holds the view cache.
    files_dir: std::path::PathBuf,
    /// The destination holding the file.
    destination: String,
    /// The digest of the edition's file rows.
    files_digest: String,
    /// The audio track's `tkhd` id.
    track: u32,
}

/// The size of `stored`, in bytes.
///
/// # Errors
///
/// [`SampleFailure::Unavailable`] when the destination lacks the file or
/// does not answer.
async fn size_of(stored: &StoredFile) -> Result<u64, SampleFailure> {
    crate::stream_views::stored_size(stored.backend.as_ref(), &stored.key)
        .await
        .map_err(|err| SampleFailure::Unavailable(err.to_string()))
}

/// Starts cutting a sample from one stream of `stored`, through its
/// single-stream view.
///
/// # Errors
///
/// [`SampleFailure`] when there is no view or the worker cannot cut it.
async fn cut_view(
    stored: StoredFile,
    view: StoredView,
    start_ms: u64,
    codec: SampleCodec,
) -> Result<SampleCut, SampleFailure> {
    use crate::stream_views::{view_of, ViewFile, ViewKey};
    let size = size_of(&stored).await?;
    let key = ViewKey {
        destination: &view.destination,
        key: &stored.key,
        files_digest: &view.files_digest,
        track: view.track,
    };
    let view = view_of(&view.files_dir, stored.backend.as_ref(), key, size)
        .await
        .map_err(|err| SampleFailure::Unavailable(err.to_string()))?;
    let size = view.len();
    let source = ViewFile { view, stored };
    let stream = bookclerk_media::pool()
        .stream_sample(size, start_ms, SAMPLE_LENGTH_MS, codec, source)
        .await?;
    Ok(worker_chunks(stream))
}

/// Starts cutting a sample from `stored` read whole.
///
/// # Errors
///
/// [`SampleFailure`] when the file cannot be read or the worker cannot cut
/// it.
async fn cut_whole(
    stored: StoredFile,
    start_ms: u64,
    codec: SampleCodec,
) -> Result<SampleCut, SampleFailure> {
    let size = size_of(&stored).await?;
    let stream = bookclerk_media::pool()
        .stream_sample(size, start_ms, SAMPLE_LENGTH_MS, codec, stored)
        .await?;
    Ok(worker_chunks(stream))
}

/// `POST /api/discover/title-sample` request: the title as title-meta
/// sees it, and the edition this library holds of it, when it holds one.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct TitleSampleQuery {
    /// The title, its identifiers and the stores that list it.
    #[serde(flatten)]
    title: bookclerk_discover::TitleMetaQuery,
    /// The library edition the caller would hear a sample of (an `id` in a
    /// work's `editions`); the stores are asked only when this node cannot
    /// cut a sample from it.
    #[serde(default)]
    #[schema(example = "5d2c8e1a-7b3f-4a6e-9c0d-1e2f3a4b5c6d")]
    edition_id: Option<String>,
}

/// One format a sample is offered in.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct SampleFormatJson {
    /// The `format` to add to the sample path.
    #[schema(example = "opus")]
    format: &'static str,
    /// The `Content-Type` it is served with, to test with `canPlayType`. A
    /// sample whose source states no duration is served as `audio/mpeg`
    /// instead, whichever format was asked for.
    #[schema(example = "audio/mp4; codecs=opus")]
    content_type: &'static str,
}

/// `POST /api/discover/title-sample` answer. At most one path is given;
/// none means no sample can be played here, so the app shows no sample
/// control.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[doc(hidden)]
pub struct TitleSampleJson {
    /// Same-origin path of a sample cut from the held edition
    /// (`GET /api/library/editions/{id}/sample`); present when the caller
    /// may hear that edition and this node reaches its audio.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(example = "/api/library/editions/5d2c8e1a-7b3f-4a6e-9c0d-1e2f3a4b5c6d/sample")]
    edition_sample_path: Option<String>,
    /// Same-origin path of a storefront's sample of the title, to play
    /// with `GET`; absent when an edition sample is offered instead, or no
    /// store that lists the title offers one.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(
        example = "/api/samples/aHR0cHM6Ly9zYW1wbGVzLmV4YW1wbGUvYS5tcDM.q2fW1n4bJm0Rg9xV3kTzPA"
    )]
    sample_path: Option<String>,
    /// The formats either path plays in, best first: a player takes the
    /// first its `canPlayType` accepts and adds `?format=` to the path.
    /// The last plays everywhere. Absent when no path is given.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    formats: Vec<SampleFormatJson>,
}

/// Every format a sample is offered in, best first.
fn offered_formats() -> Vec<SampleFormatJson> {
    SampleCodec::PREFERRED
        .into_iter()
        .map(|codec| SampleFormatJson {
            format: codec.name(),
            content_type: codec.content_type(),
        })
        .collect()
}

/// True when the media worker decodes `stream`.
fn decodable(stream: &AudioStream) -> bool {
    stream
        .codec
        .is_some_and(bookclerk_media::capabilities::decodes)
}

/// The stream the media worker plays when it is given a whole file: the
/// first of `streams` it can decode.
fn worker_stream(streams: &[AudioStream]) -> Option<&AudioStream> {
    streams.iter().find(|stream| decodable(stream))
}

/// The edition sample path for edition `id`, when the caller may hear it
/// and this node can cut a sample from it: the playback plan's rights
/// check passes and one of this node's destinations holds its audio. Cuts
/// nothing.
async fn edition_sample_here(state: &AppState, headers: &HeaderMap, id: &str) -> Option<String> {
    const ROUTE: &str = "POST /api/discover/title-sample";
    let user_id = listener(state, headers).await.ok()?;
    let library = state.library_snapshot().await;
    let edition = edition_in_scope(state, &library, headers, id, ROUTE)
        .await
        .ok()?;
    let plan = plan_playback(&library, user_id, &edition.edition_id)
        .await
        .ok()??;
    let destinations = owner_destinations(state).await.ok()?;
    playable_here(&plan, &destinations)?;
    Some(format!(
        "/api/library/editions/{}/sample",
        edition.edition_id
    ))
}

/// Finds the sample a title's details can play: one cut from the held
/// edition when this node can, else a storefront's.
#[utoipa::path(
    post,
    path = "/api/discover/title-sample",
    request_body = TitleSampleQuery,
    responses(
        (status = 200, description = "The path of the sample to play (the held edition's, else a store's; neither when no sample can be played here: no confined media worker, or no source offers one) and the formats it plays in, best first.", body = TitleSampleJson),
        (status = 400, description = "The query is malformed or too large.", body = String, content_type = "text/plain", example = json!("title, asin, or isbn is required")),
    ),
)]
pub(crate) async fn post_title_sample(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<TitleSampleQuery>,
) -> Result<Json<TitleSampleJson>, (StatusCode, String)> {
    crate::api::validate_title_meta_query(&body.title)?;
    let none = TitleSampleJson {
        edition_sample_path: None,
        sample_path: None,
        formats: Vec::new(),
    };
    // Every sample is cut by the confined worker: without one, none plays.
    if !bookclerk_media::pool().has_worker() {
        return Ok(Json(none));
    }
    if let Some(id) = body.edition_id.as_deref().map(str::trim) {
        if let Some(path) = edition_sample_here(&state, &headers, id).await {
            // A held book's own sample never calls out to a store.
            return Ok(Json(TitleSampleJson {
                edition_sample_path: Some(path),
                sample_path: None,
                formats: offered_formats(),
            }));
        }
    }
    let sources = state.sources.read().await;
    // Only a URL this node can sign is worth taking: a store whose record
    // carries another kind gives way to the next store's.
    let url = bookclerk_discover::resolve_title_sample(&body.title, &sources, is_coverable).await;
    let sample_path = url.and_then(|url| state.samples.path_for(&url));
    Ok(Json(TitleSampleJson {
        formats: if sample_path.is_some() {
            offered_formats()
        } else {
            Vec::new()
        },
        sample_path,
        ..none
    }))
}

/// Plays a storefront's sample of a title.
#[utoipa::path(
    get,
    path = "/api/samples/{token}",
    params(
        ("token" = String, Path, description = "Opaque token from a `sample_path`."),
        SampleFormatQuery,
        ("Range" = Option<String>, Header, description = "One byte range (`bytes=A-B`, `bytes=A-` or `bytes=-N`) of the sample; anything else reads the whole sample. A range of a sample still being cut is answered as soon as its bytes are encoded; one whose source states no duration has no size yet and is always read whole."),
    ),
    responses(
        (status = 200, description = "The sample, re-encoded in the format asked for at the source's channels and about its bit rate. A sample not kept yet streams as the media worker encodes it, with the `Content-Length` its source's duration states (without one, and always in MP3, when the source states none).", content((crate::openapi::BinaryBody = "audio/mp4"), (crate::openapi::BinaryBody = "audio/mpeg"))),
        (status = 206, description = "The requested byte range, with `Content-Range`.", content((crate::openapi::BinaryBody = "audio/mp4"), (crate::openapi::BinaryBody = "audio/mpeg"))),
        (status = 400, description = "`format` names no format a sample is encoded in (`unknown_format`).", body = ErrorMessage, example = json!({"error": "unknown_format"})),
        (status = 404, description = "The token was not issued by this node (`unknown_sample`).", body = ErrorMessage, example = json!({"error": "unknown_sample"})),
        (status = 416, description = "The range starts at or past the end of the sample (`range_not_satisfiable`); `Content-Range` states the size.", body = ErrorMessage, example = json!({"error": "range_not_satisfiable"})),
        (status = 422, description = "The store's sample could not be downloaded or decoded (`no_sample`).", body = ErrorMessage, example = json!({"error": "no_sample"})),
        (status = 503, description = "No `mediaDownload` plugin or confined media worker is available; retry (`unavailable`).", body = ErrorMessage, example = json!({"error": "unavailable"})),
    ),
)]
pub(crate) async fn get_store_sample(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    AxumPath(token): AxumPath<String>,
    Query(query): Query<SampleFormatQuery>,
) -> Result<Response, SampleError> {
    const ROUTE: &str = "GET /api/samples/{token}";
    let codec = query.codec()?;
    let url = state
        .samples
        .open_token(&token)
        .ok_or_else(|| refuse(StatusCode::NOT_FOUND, "unknown_sample"))?;
    let cache_key = format!("store\n{url}\n{}", codec.content_type());
    let integrations = Arc::clone(&state.integrations);
    let body = state
        .samples
        .sample(&cache_key, || async move {
            let (downloading, size) = download(&integrations, url).await?;
            let stream = bookclerk_media::pool()
                .stream_sample(
                    size,
                    0,
                    bookclerk_media::pcm_wire::MAX_SAMPLE_MS,
                    codec,
                    downloading,
                )
                .await?;
            Ok(worker_chunks(stream))
        })
        .await
        .map_err(|failure| failure.answer(ROUTE))?;
    Ok(sample_response(
        body,
        headers.get(header::RANGE),
        codec,
        STORE_CACHE_CONTROL,
    ))
}

/// Starts downloading a store's sample through the deployed
/// `mediaDownload` plugins, in order, until one begins a body: a plugin
/// that refuses audio, fails, or answers without a body passes the
/// download to the next. The body streams in while the worker cuts it.
///
/// # Returns
///
/// The body as it arrives, and its size: the length the plugin stated,
/// or, when it stated none, the length once it has all arrived.
///
/// # Errors
///
/// [`SampleFailure::Unavailable`] when no plugin fetches remote media or
/// every call failed, [`SampleFailure::Refused`] when a plugin answered
/// and none sent the sample.
#[doc(hidden)]
pub async fn download(
    integrations: &tokio::sync::RwLock<bookclerk_integrations::IntegrationRegistry>,
    url: String,
) -> Result<(Downloading, u64), SampleFailure> {
    let fetchers = integrations.read().await.media_downloaders();
    let mut failure = SampleFailure::Unavailable("no deployed plugin fetches remote media".into());
    let cap = u64::from(bookclerk_plugin_abi::MAX_AUDIO_BYTES);
    for fetcher in fetchers {
        let params = bookclerk_plugin_abi::MediaDownloadParams {
            urls: vec![url.clone()],
            max_bytes: bookclerk_plugin_abi::MAX_AUDIO_BYTES,
            conditions: Vec::new(),
            media: bookclerk_plugin_abi::RemoteMedia::Audio,
            ..bookclerk_plugin_abi::MediaDownloadParams::default()
        };
        let ahead = Arc::clone(&fetcher);
        let (sender, mut events) = tokio::sync::mpsc::channel(DOWNLOAD_CHUNKS_AHEAD);
        let call =
            bookclerk_config::task::spawn(
                async move { fetcher.stream_media(params, sender).await },
            );
        let content_length = match events.recv().await {
            Some(MediaBodyEvent::Begin { content_length }) => content_length,
            Some(MediaBodyEvent::Bytes(_)) => {
                failure = SampleFailure::Refused("the sample's bytes came before it began".into());
                continue;
            }
            None => {
                // No body: the call's answer says why.
                match call.await {
                    Ok(Ok(answers)) => {
                        let error = answers.into_iter().next().and_then(|answer| answer.error);
                        failure = SampleFailure::Refused(error.unwrap_or_else(|| "no body".into()));
                    }
                    // A refusal from an earlier plugin says more than a
                    // failed call.
                    Ok(Err(err)) if matches!(failure, SampleFailure::Unavailable(_)) => {
                        failure = SampleFailure::Unavailable(format!("sample fetch failed: {err}"));
                    }
                    Err(err) if matches!(failure, SampleFailure::Unavailable(_)) => {
                        failure = SampleFailure::Unavailable(format!("sample fetch failed: {err}"));
                    }
                    Ok(Err(_)) | Err(_) => {}
                }
                continue;
            }
        };
        if content_length.is_some_and(|len| len > cap) {
            // The plugin refuses the body past the cap anyway; a stated
            // size over it would only fail the cut later.
            failure = SampleFailure::Refused(format!("the sample is larger than {cap} bytes"));
            call.abort();
            continue;
        }
        let (mut body, feed) = Downloading::new(content_length.unwrap_or(cap));
        if let Some(size) = content_length {
            body = body.fetching_ahead(size, fetch_ahead(ahead, url.clone(), size));
        }
        bookclerk_config::task::spawn(async move {
            let mut whole = true;
            while let Some(event) = events.recv().await {
                let pushed = match event {
                    MediaBodyEvent::Bytes(bytes) => feed.push(&bytes).is_ok(),
                    MediaBodyEvent::Begin { .. } => false,
                };
                if !pushed {
                    whole = false;
                    break;
                }
            }
            drop(events);
            // The plugin's answer says whether the body arrived whole.
            let answered = matches!(
                call.await,
                Ok(Ok(answers)) if answers.first().is_some_and(|answer| answer.error.is_none())
            );
            feed.end(whole && answered);
        });
        let size = match content_length {
            Some(len) => len,
            None => body
                .finished_len()
                .await
                .map_err(|err| SampleFailure::Refused(err.to_string()))?,
        };
        return Ok((body, size));
    }
    Err(failure)
}

/// Fetches ranges of the sample at `url` through `fetcher`, the plugin that
/// is downloading it: the end of an MP4, whose index the worker reads before
/// any audio.
///
/// A range counts only when it is of a body of `size` bytes, the one being
/// downloaded. Like the download, its bytes are untrusted and only the
/// worker decodes them.
fn fetch_ahead(
    fetcher: Arc<dyn bookclerk_integrations::Integration>,
    url: String,
    size: u64,
) -> FetchAhead {
    Arc::new(move |span| {
        let fetcher = Arc::clone(&fetcher);
        let url = url.clone();
        Box::pin(async move {
            let length = u32::try_from(span.len).ok()?;
            let params = bookclerk_plugin_abi::MediaDownloadParams {
                urls: vec![url],
                max_bytes: length,
                media: bookclerk_plugin_abi::RemoteMedia::Audio,
                range_start: span.offset,
                range_length: length,
                ..bookclerk_plugin_abi::MediaDownloadParams::default()
            };
            match fetcher.download_media(params).await {
                Ok(answers) => {
                    let answer = answers.into_iter().next()?;
                    if let Some(error) = answer.error {
                        tracing::debug!(error, "no range of a store's sample; waiting for it");
                        return None;
                    }
                    answer.body.filter(|_| answer.complete_length == Some(size))
                }
                Err(err) => {
                    tracing::debug!(error = %err, "no range of a store's sample; waiting for it");
                    None
                }
            }
        })
    })
}

/// Chunks of a store sample's download held between the plugin and the
/// worker; the plugin's download waits once they are full.
const DOWNLOAD_CHUNKS_AHEAD: usize = 16;

#[cfg(test)]
mod tests {
    use bookclerk_tags::AudioCodec;

    use super::*;

    #[test]
    fn a_whole_file_plays_its_first_decodable_stream() {
        let stream = |track_ref, codec| AudioStream {
            track_ref,
            codec,
            ..AudioStream::default()
        };
        // No build decodes AC-4, and a codec nobody named is no better.
        let streams = [
            stream(1, None),
            stream(2, Some(AudioCodec::Ac4)),
            stream(3, Some(AudioCodec::Aac)),
            stream(4, Some(AudioCodec::Mp3)),
        ];
        assert_eq!(worker_stream(&streams).map(|s| s.track_ref), Some(3));
        assert!(worker_stream(&streams[..2]).is_none());
    }
}
