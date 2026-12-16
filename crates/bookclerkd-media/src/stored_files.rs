//! Streaming a stored file to a reader: the answer of a copy download
//! (`node_api::copies`) and of a play session's track (`playback`).

use std::pin::Pin;

use axum::body::{Body, Bytes};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_node_proto::{parse_copy_range, CopyRange};
use bookclerk_storage::{ByteRange, StorageBackend};
use tokio::io::{AsyncRead, AsyncReadExt as _};

use crate::http_error::ErrorMessage;

/// Bytes read from the destination per chunk of the response body.
const CHUNK_BYTES: usize = 64 * 1024;

/// A JSON refusal.
fn refusal(code: StatusCode, error: &'static str) -> Response {
    (code, Json(ErrorMessage::new(error))).into_response()
}

/// A response body that reads `reader` to its end, a chunk at a time.
fn body_of(reader: Pin<Box<dyn AsyncRead + Send>>) -> Body {
    Body::from_stream(futures::stream::unfold(Some(reader), |state| async move {
        let mut reader = state?;
        let mut chunk = vec![0u8; CHUNK_BYTES];
        match reader.read(&mut chunk).await {
            Ok(0) => None,
            Ok(read) => {
                chunk.truncate(read);
                Some((Ok::<_, std::io::Error>(Bytes::from(chunk)), Some(reader)))
            }
            // The connection ends short of the stated length, which the
            // reader sees as a failed download.
            Err(err) => Some((Err(err), None)),
        }
    }))
}

/// Streams the file at `key` on `destination`, whole or the one byte
/// range a `Range` header asks for: the answer of a copy download and of
/// a play session's track.
///
/// The file is streamed from the destination and never staged here. The
/// caller has already decided the request may read it.
///
/// # Arguments
///
/// * `destination` - The destination that holds the file.
/// * `key` - The file's storage key there.
/// * `range` - The request's `Range` header, when it sent one
///   (`bookclerk_node_proto::parse_copy_range`: one range is honoured,
///   anything else reads the whole file).
/// * `content_type` - The media type to state.
///
/// # Returns
///
/// 200 or 206 with the bytes, `Accept-Ranges: bytes` and
/// `Cache-Control: no-store`; 416 `range_not_satisfiable` with the size
/// in `Content-Range`; or 503 `unavailable` when the destination does not
/// hold the file or cannot be read.
pub async fn serve_file(
    destination: &dyn StorageBackend,
    key: &str,
    range: Option<&HeaderValue>,
    content_type: HeaderValue,
) -> Response {
    let unavailable = || refusal(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
    let size = match destination.head(key).await {
        Ok(Some(probe)) => probe.size,
        // The row says the file is there; the destination disagrees.
        Ok(None) => return unavailable(),
        Err(err) => {
            tracing::warn!(error = %err, "could not size a stored file");
            return unavailable();
        }
    };
    let range = range
        .and_then(|value| value.to_str().ok())
        .map_or(CopyRange::Whole, |value| parse_copy_range(value, size));
    let (status, read, length, content_range) = match range {
        CopyRange::Whole => (StatusCode::OK, None, size, None),
        CopyRange::Part { offset, length } => (
            StatusCode::PARTIAL_CONTENT,
            Some(ByteRange {
                offset,
                length: Some(length),
            }),
            length,
            Some(format!("bytes {offset}-{}/{size}", offset + (length - 1))),
        ),
        CopyRange::Unsatisfiable => {
            let mut response = refusal(StatusCode::RANGE_NOT_SATISFIABLE, "range_not_satisfiable");
            if let Ok(value) = HeaderValue::from_str(&format!("bytes */{size}")) {
                response.headers_mut().insert(header::CONTENT_RANGE, value);
            }
            return response;
        }
    };
    let body = if length == 0 {
        Body::empty()
    } else {
        match destination.get_stream(key, read).await {
            Ok((_, reader)) => body_of(reader),
            Err(err) => {
                tracing::warn!(error = %err, "could not read a stored file");
                return unavailable();
            }
        }
    };
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, content_type);
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    if let Some(value) = content_range.and_then(|text| HeaderValue::from_str(&text).ok()) {
        headers.insert(header::CONTENT_RANGE, value);
    }
    response
}
