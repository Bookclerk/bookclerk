//! Book samples: a few minutes of a book to hear from its details, which
//! never count as listening (`docs/adr/book-samples.md`).
//!
//! | Route | What it does |
//! |---|---|
//! | `GET /api/library/editions/{id}/sample` | A sample cut from an edition this node holds |
//! | `POST /api/discover/title-sample` | Which sample a title's details can play: the held edition's path when this node can cut one, else a storefront's, else none |
//! | `GET /api/samples/{token}` | That storefront sample's audio |
//!
//! - **Never listening.** No route here opens a play session, reads or
//!   writes progress, or publishes an event, so a sample moves no position,
//!   marks nothing finished and feeds nothing Discover learns taste from.
//! - **One encoding.** Both kinds of sample are cut and encoded by the
//!   media worker ([`bookclerk_media::MediaPool::cut_sample`]), jailed to
//!   no path and no network: mono MP3 at 64 kbit/s. The bytes served are
//!   never the stored file's or the store's own bytes.
//! - **Own samples.** An edition's sample starts at its second chapter when
//!   its first is shorter than [`OPENING_MAX_MS`] (opening credits, a
//!   store's announcement), else at its start, and runs
//!   [`SAMPLE_LENGTH_MS`]. Anyone who may see the edition may hear it, as
//!   with streaming; the worker reads the file from the destination one
//!   block at a time.
//! - **Store samples.** A storefront declares a sample on its catalog
//!   record (`CatalogHit.sampleUrl`). The title-sample route asks the
//!   stores that list a title, signs the URL into a same-origin path with
//!   this node's own key (as cover paths are signed), and only a path this
//!   node issued is fetched. The first `mediaDownload` plugin downloads it with
//!   `media = audio` (public `https` hosts only, at most
//!   [`bookclerk_plugin_abi::MAX_AUDIO_BYTES`]); the host makes no request
//!   of its own. A store sample is cut to at most
//!   [`bookclerk_media::pcm_wire::MAX_SAMPLE_MS`].
//! - **Streaming.** A sample not yet kept is answered as the worker
//!   encodes it ([`bookclerk_media::MediaPool::stream_sample`]): the
//!   response starts with the first encoded bytes, so a player starts
//!   within a second instead of waiting for the whole cut. The cut runs to
//!   its end and is kept even when the listener leaves early.
//! - **Cache.** Encoded samples are kept in `cache/samples/`, named by a
//!   digest of what they were cut from (for an edition, the files the
//!   playback plan lists), so a changed file gets a new sample. The least
//!   recently served are removed once the folder passes
//!   [`CACHE_BUDGET_BYTES`].

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_cover::token::is_coverable;
use bookclerk_library::control_plane::plan_playback;
use bookclerk_node_proto::{parse_copy_range, CopyRange};
use bookclerk_storage::StorageBackend;
use serde::{Deserialize, Serialize};

use crate::api::AppState;
use crate::http_error::ErrorMessage;
use crate::library_works::read_failed;
use crate::node_api::uploads::owner_destinations;
use crate::playback::{edition_in_scope, listener, playable_here};

pub(crate) use bookclerkd_core::samples::*;

/// A sample as a response: a kept one whole or by range
/// ([`mp3_response`]), a live one as it is made. A live answer has no
/// length yet, so it ignores `Range` and answers the whole sample.
fn sample_response(body: SampleBody, range: Option<&HeaderValue>, cache: &'static str) -> Response {
    let rx = match body {
        SampleBody::Whole(bytes) => return mp3_response(bytes, range, cache),
        SampleBody::Live(rx) => rx,
    };
    let stream = futures::stream::unfold(rx, |mut rx| async move {
        let next = rx.recv().await?;
        Some((next, rx))
    });
    let mut response = Response::new(Body::from_stream(stream));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/mpeg"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    response
}

/// An MP3 sample as a response: whole, or the one byte range a `Range`
/// header asks for.
fn mp3_response(bytes: Vec<u8>, range: Option<&HeaderValue>, cache: &'static str) -> Response {
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let range = range
        .and_then(|value| value.to_str().ok())
        .map_or(CopyRange::Whole, |value| parse_copy_range(value, size));
    let (status, body, content_range) = match range {
        CopyRange::Whole => (StatusCode::OK, bytes, None),
        CopyRange::Part { offset, length } => {
            let part = usize::try_from(offset)
                .ok()
                .zip(usize::try_from(length).ok())
                .and_then(|(from, len)| bytes.get(from..from.checked_add(len)?))
                .map(<[u8]>::to_vec)
                .unwrap_or_default();
            let last = offset + length.saturating_sub(1);
            (
                StatusCode::PARTIAL_CONTENT,
                part,
                Some(format!("bytes {offset}-{last}/{size}")),
            )
        }
        CopyRange::Unsatisfiable => {
            let mut response =
                refuse(StatusCode::RANGE_NOT_SATISFIABLE, "range_not_satisfiable").into_response();
            if let Ok(value) = HeaderValue::from_str(&format!("bytes */{size}")) {
                response.headers_mut().insert(header::CONTENT_RANGE, value);
            }
            return response;
        }
    };
    let length = body.len();
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("audio/mpeg"));
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    if let Some(value) = content_range.and_then(|text| HeaderValue::from_str(&text).ok()) {
        headers.insert(header::CONTENT_RANGE, value);
    }
    response
}

/// Plays a few minutes of an edition this node holds.
#[utoipa::path(
    get,
    path = "/api/library/editions/{id}/sample",
    params(
        ("id" = String, Path, description = "Edition id (an `id` in a work's `editions`)."),
        ("Range" = Option<String>, Header, description = "One byte range (`bytes=A-B`, `bytes=A-` or `bytes=-N`) of a sample already kept; anything else, or a sample still being cut, reads the whole sample."),
    ),
    responses(
        (status = 200, description = "The sample: mono MP3, five minutes or the rest of the first file. A sample not kept yet streams as the media worker encodes it, without `Content-Length`.", body = crate::openapi::BinaryBody, content_type = "audio/mpeg"),
        (status = 206, description = "The requested byte range, with `Content-Range`.", body = crate::openapi::BinaryBody, content_type = "audio/mpeg"),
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
) -> Result<Response, SampleError> {
    const ROUTE: &str = "GET /api/library/editions/{id}/sample";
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
    let (destination_id, track_key, single_file) = {
        let (destination, tracks) = playable_here(&plan, &destinations).ok_or_else(no_sample)?;
        let first = tracks.first().ok_or_else(no_sample)?;
        (destination.id.clone(), first.key.clone(), tracks.len() == 1)
    };
    // Chapter starts are on the copy's timeline, which is the first
    // file's only when there is one file. The chapters are the ones the
    // player shows for this same copy: the edition's list, or the copy's
    // own when its running time is off the list's timeline. A copy off
    // the timeline with no chapters of its own starts at zero.
    let start_ms = if single_file {
        let chapters = library
            .chapters_for_copy(
                &edition.edition_id,
                &destination_id,
                std::slice::from_ref(&track_key),
            )
            .await
            .map_err(|err| read_failed(ROUTE, &err))?;
        let own_ms = library
            .edition_audio_files(&edition.edition_id)
            .await
            .map_err(|err| read_failed(ROUTE, &err))?
            .into_iter()
            .find(|file| file.destination == destination_id && file.storage_key == track_key)
            .and_then(|file| file.stream.duration_ms);
        let starts: Vec<u64> = chapters
            .filter(|found| on_copy_timeline(found.runtime_ms, own_ms))
            .map(|found| top_level_starts(found.list.chapters()))
            .unwrap_or_default();
        sample_start(&starts)
    } else {
        0
    };
    let digest = plan.digest(&destination_id).unwrap_or_default().to_owned();
    let cache_key = format!(
        "edition\n{}\n{destination_id}\n{digest}\n{track_key}\n{start_ms}\n{SAMPLE_LENGTH_MS}",
        edition.edition_id
    );
    let backend = destinations
        .into_iter()
        .find(|destination| destination.id == destination_id)
        .map(|destination| destination.backend)
        .ok_or_else(no_sample)?;
    let body = state
        .samples
        .sample(&cache_key, || cut_stored(backend, track_key, start_ms))
        .await
        .map_err(|failure| failure.answer(ROUTE))?;
    Ok(sample_response(
        body,
        headers.get(header::RANGE),
        EDITION_CACHE_CONTROL,
    ))
}

/// Starts cutting an edition's sample from its file on a destination.
async fn cut_stored(
    backend: Box<dyn StorageBackend>,
    key: String,
    start_ms: u64,
) -> Result<SampleChunks, SampleFailure> {
    let size = match backend.head(&key).await {
        Ok(Some(probe)) => probe.size,
        Ok(None) => return Err(SampleFailure::Unavailable("the file is not stored".into())),
        Err(err) => return Err(SampleFailure::Unavailable(err.to_string())),
    };
    let stream = bookclerk_media::pool()
        .stream_sample(
            size,
            start_ms,
            SAMPLE_LENGTH_MS,
            StoredFile { backend, key },
        )
        .await?;
    Ok(worker_chunks(stream))
}

/// `POST /api/discover/title-sample` request: the title as title-meta
/// sees it, and the edition this library holds of it, when it holds one.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
pub(crate) struct TitleSampleQuery {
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

/// `POST /api/discover/title-sample` answer. At most one path is given;
/// none means no sample can be played here, so the app shows no sample
/// control.
#[derive(Debug, Serialize, utoipa::ToSchema)]
pub(crate) struct TitleSampleJson {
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
        (status = 200, description = "The path of the sample to play: the held edition's, else a store's; neither when no sample can be played here (no confined media worker, or no source offers one).", body = TitleSampleJson),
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
    };
    // Every sample is cut by the confined worker: without one, none plays.
    if !bookclerk_media::pool().is_isolated() {
        return Ok(Json(none));
    }
    if let Some(id) = body.edition_id.as_deref().map(str::trim) {
        if let Some(path) = edition_sample_here(&state, &headers, id).await {
            // A held book's own sample never calls out to a store.
            return Ok(Json(TitleSampleJson {
                edition_sample_path: Some(path),
                sample_path: None,
            }));
        }
    }
    let sources = state.sources.read().await;
    // Only a URL this node can sign is worth taking: a store whose record
    // carries another kind gives way to the next store's.
    let url = bookclerk_discover::resolve_title_sample(&body.title, &sources, is_coverable).await;
    Ok(Json(TitleSampleJson {
        sample_path: url.and_then(|url| state.samples.path_for(&url)),
        ..none
    }))
}

/// Plays a storefront's sample of a title.
#[utoipa::path(
    get,
    path = "/api/samples/{token}",
    params(
        ("token" = String, Path, description = "Opaque token from a `sample_path`."),
        ("Range" = Option<String>, Header, description = "One byte range (`bytes=A-B`, `bytes=A-` or `bytes=-N`) of a sample already kept; anything else, or a sample still being cut, reads the whole sample."),
    ),
    responses(
        (status = 200, description = "The sample, re-encoded: mono MP3. A sample not kept yet streams as the media worker encodes it, without `Content-Length`.", body = crate::openapi::BinaryBody, content_type = "audio/mpeg"),
        (status = 206, description = "The requested byte range, with `Content-Range`.", body = crate::openapi::BinaryBody, content_type = "audio/mpeg"),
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
) -> Result<Response, SampleError> {
    const ROUTE: &str = "GET /api/samples/{token}";
    let url = state
        .samples
        .open_token(&token)
        .ok_or_else(|| refuse(StatusCode::NOT_FOUND, "unknown_sample"))?;
    let cache_key = format!("store\n{url}");
    let integrations = Arc::clone(&state.integrations);
    let body = state
        .samples
        .sample(&cache_key, || async move {
            let downloaded = download(&integrations, url).await?;
            let size = u64::try_from(downloaded.len()).unwrap_or(u64::MAX);
            let stream = bookclerk_media::pool()
                .stream_sample(
                    size,
                    0,
                    bookclerk_media::pcm_wire::MAX_SAMPLE_MS,
                    Downloaded(downloaded),
                )
                .await?;
            Ok(worker_chunks(stream))
        })
        .await
        .map_err(|failure| failure.answer(ROUTE))?;
    Ok(sample_response(
        body,
        headers.get(header::RANGE),
        STORE_CACHE_CONTROL,
    ))
}

/// Downloads a store's sample through the deployed `mediaDownload` plugins, in
/// order, until one hands back a body: a plugin that refuses audio, fails,
/// or answers without a body passes the download to the next.
///
/// # Errors
///
/// [`SampleFailure::Unavailable`] when no plugin fetches remote media or
/// every call failed, [`SampleFailure::Refused`] when a plugin answered
/// and none returned the sample.
async fn download(
    integrations: &tokio::sync::RwLock<bookclerk_integrations::IntegrationRegistry>,
    url: String,
) -> Result<Vec<u8>, SampleFailure> {
    let fetchers = integrations.read().await.media_downloaders();
    let mut failure = SampleFailure::Unavailable("no deployed plugin fetches remote media".into());
    for fetcher in fetchers {
        let params = bookclerk_plugin_abi::MediaDownloadParams {
            urls: vec![url.clone()],
            max_bytes: bookclerk_plugin_abi::MAX_AUDIO_BYTES,
            conditions: Vec::new(),
            media: bookclerk_plugin_abi::RemoteMedia::Audio,
        };
        let answer = match fetcher.download_media(params).await {
            Ok(fetched) => fetched.into_iter().next(),
            Err(err) => {
                // A refusal from an earlier plugin says more than a failed call.
                if matches!(failure, SampleFailure::Unavailable(_)) {
                    failure = SampleFailure::Unavailable(format!("sample fetch failed: {err}"));
                }
                continue;
            }
        };
        match answer.map(|answer| (answer.body, answer.error)) {
            Some((Some(bytes), _)) => return Ok(bytes),
            Some((None, Some(error))) => failure = SampleFailure::Refused(error),
            Some((None, None)) => failure = SampleFailure::Refused("no body".into()),
            None => failure = SampleFailure::Refused("no answer for the sample".into()),
        }
    }
    Err(failure)
}

#[cfg(test)]
#[path = "samples_tests.rs"]
mod tests;
