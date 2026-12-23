//! Single-stream views of stored MP4s: one language of a file that holds
//! several, served to a player as a file of its own
//! (`docs/adr/audio-streams.md`, decision 5).
//!
//! A view is a header (the file's `ftyp`, its `moov` rebuilt around one
//! audio track, and an `mdat` header) followed by one byte range of the
//! stored file, the span of that track's chunks. The confined media
//! worker builds the header on the first request
//! ([`bookclerk_media::MediaPool::stream_view`]); this node keeps it in
//! `cache/stream-views/`, keyed by the destination, the storage key, the
//! file's size, the digest of the edition's file rows and the track, so a
//! replaced file never meets an old header. Each later request reads only
//! the bytes it asks for: the header part from the cache, the rest from
//! the destination.
//!
//! A cache entry is the view's range (two big-endian `u64`s: where the
//! media starts in the stored file and how long it is) followed by the
//! header. The oldest entries go once the cache passes
//! [`CACHE_BUDGET_BYTES`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::SystemTime;

use axum::body::{Body, Bytes};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_media::{ByteSpan, RangeSource, ViewRange};
use bookclerk_node_proto::{parse_copy_range, CopyRange};
use bookclerk_storage::{ByteRange, StorageBackend};
use bookclerkd_core::samples::StoredFile;
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};

use crate::http_error::ErrorMessage;

/// Bytes `cache/stream-views/` may hold before the oldest views are
/// removed. A view's header is a few MiB at most for a long book.
pub const CACHE_BUDGET_BYTES: u64 = 512 * 1024 * 1024;

/// Extension of a cache entry.
const VIEW_EXTENSION: &str = "view";

/// Bytes before the header in a cache entry: the view's range.
const PREFIX_BYTES: u64 = 16;

/// Bytes read per chunk of the header part of a response.
const CHUNK_BYTES: usize = 64 * 1024;

/// Which view of which stored file.
#[derive(Debug, Clone, Copy)]
pub struct ViewKey<'a> {
    /// The destination holding the file.
    pub destination: &'a str,
    /// The file's storage key there.
    pub key: &'a str,
    /// The digest of the edition's file rows the caller authorized
    /// against: a changed row makes a new key.
    pub files_digest: &'a str,
    /// The audio track's `tkhd` id (the stream's `track_ref`).
    pub track: u32,
}

impl ViewKey<'_> {
    /// The cache entry's file name for the file at `size` bytes.
    fn file_name(&self, size: u64) -> String {
        let mut hash = Sha256::new();
        for part in [
            self.destination.as_bytes(),
            self.key.as_bytes(),
            self.files_digest.as_bytes(),
        ] {
            hash.update(u64::try_from(part.len()).unwrap_or(u64::MAX).to_be_bytes());
            hash.update(part);
        }
        hash.update(size.to_be_bytes());
        hash.update(self.track.to_be_bytes());
        format!("{}.{VIEW_EXTENSION}", hex::encode(hash.finalize()))
    }
}

/// A view kept in the cache, with the entry held open: a request that
/// found it reads it to the end even when the cache is trimmed meanwhile
/// (an open file outlives its removal on Unix, and on Windows it cannot
/// be removed while open).
#[derive(Debug, Clone)]
pub struct CachedView {
    /// The cache entry.
    path: PathBuf,
    /// The entry, open.
    file: Arc<tokio::sync::Mutex<tokio::fs::File>>,
    /// The header's length in bytes.
    header_len: u64,
    /// Where the view's media lies in the stored file.
    range: ViewRange,
}

impl PartialEq for CachedView {
    fn eq(&self, other: &Self) -> bool {
        (&self.path, self.header_len, self.range) == (&other.path, other.header_len, other.range)
    }
}

impl CachedView {
    /// The view's whole length in bytes, header and media.
    #[must_use]
    pub fn len(&self) -> u64 {
        self.header_len.saturating_add(self.range.source_len)
    }

    /// Whether the view holds nothing (never true for a kept view).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Why a view could not be had.
#[derive(Debug)]
pub enum ViewError {
    /// The destination does not hold the file or could not be read.
    Unavailable(String),
    /// The worker could not build the view (not an MP4, no such track, no
    /// worker).
    Build(bookclerk_media::MediaError),
    /// The cache could not be written.
    Io(std::io::Error),
}

impl std::fmt::Display for ViewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(detail) => write!(f, "the stored file could not be read: {detail}"),
            Self::Build(err) => write!(f, "the stream view could not be built: {err}"),
            Self::Io(err) => write!(f, "the stream view could not be kept: {err}"),
        }
    }
}

impl std::error::Error for ViewError {}

impl From<bookclerk_media::MediaError> for ViewError {
    fn from(err: bookclerk_media::MediaError) -> Self {
        Self::Build(err)
    }
}

impl From<std::io::Error> for ViewError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

/// One file on a destination, read a range at a time for the view walk.
struct BackendFile<'a> {
    /// The destination.
    backend: &'a dyn StorageBackend,
    /// The file's storage key.
    key: &'a str,
}

impl RangeSource for BackendFile<'_> {
    async fn read_range(&self, span: ByteSpan) -> std::io::Result<Vec<u8>> {
        let (_, reader) = self
            .backend
            .get_stream(
                self.key,
                Some(ByteRange {
                    offset: span.offset,
                    length: Some(span.len),
                }),
            )
            .await
            .map_err(std::io::Error::other)?;
        let wanted = usize::try_from(span.len).map_err(std::io::Error::other)?;
        let mut bytes = Vec::with_capacity(wanted);
        // One byte past the span shows a destination that ignored the
        // range, without reading the rest of the file.
        reader
            .take(span.len.saturating_add(1))
            .read_to_end(&mut bytes)
            .await?;
        if bytes.len() != wanted {
            return Err(std::io::Error::other(format!(
                "the destination answered {} bytes for a {wanted}-byte range",
                bytes.len()
            )));
        }
        Ok(bytes)
    }
}

/// One lock per view being built, so concurrent requests for it wait for
/// one worker.
static BUILDS: LazyLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(Mutex::default);

/// Held while an entry is renamed into the cache and the cache trimmed.
static PUBLISHING: Mutex<()> = Mutex::new(());

/// The cache directory under `files_dir`.
#[must_use]
pub fn cache_dir(files_dir: &Path) -> PathBuf {
    files_dir.join("cache").join("stream-views")
}

/// Reads the cache entry at `path` for a stored file of `size` bytes:
/// `None` when there is none, or it is cut short or names a range outside
/// the file (it is then removed).
async fn read_entry(path: &Path, size: u64) -> Option<CachedView> {
    let mut file = tokio::fs::File::open(path).await.ok()?;
    let len = file.metadata().await.ok()?.len();
    let mut prefix = [0u8; 16];
    let read = file.read_exact(&mut prefix).await;
    let (start, rest) = prefix.split_at(8);
    let source_start = u64::from_be_bytes(start.try_into().ok()?);
    let source_len = u64::from_be_bytes(rest.try_into().ok()?);
    let fits = source_start
        .checked_add(source_len)
        .is_some_and(|end| end <= size);
    if read.is_err() || len <= PREFIX_BYTES || !fits {
        drop(file);
        let _ = tokio::fs::remove_file(path).await;
        return None;
    }
    Some(CachedView {
        path: path.to_path_buf(),
        file: Arc::new(tokio::sync::Mutex::new(file)),
        header_len: len - PREFIX_BYTES,
        range: ViewRange {
            source_start,
            source_len,
        },
    })
}

/// The view `view` names of a stored file of `size` bytes: the kept one,
/// or a new one the media worker builds and this node keeps.
///
/// # Errors
///
/// [`ViewError::Build`] when the worker refuses the file or no worker
/// runs, [`ViewError::Io`] when the cache cannot be written.
pub async fn view_of(
    files_dir: &Path,
    backend: &dyn StorageBackend,
    view: ViewKey<'_>,
    size: u64,
) -> Result<CachedView, ViewError> {
    let dir = cache_dir(files_dir);
    let name = view.file_name(size);
    let path = dir.join(&name);
    if let Some(kept) = read_entry(&path, size).await {
        return Ok(kept);
    }
    let lock = Arc::clone(
        BUILDS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(name.clone())
            .or_default(),
    );
    let built = {
        let _building = lock.lock().await;
        // Another request may have built it while this one waited.
        match read_entry(&path, size).await {
            Some(kept) => Ok(kept),
            None => build(&dir, &name, backend, view, size).await,
        }
    };
    {
        let mut builds = BUILDS.lock().unwrap_or_else(PoisonError::into_inner);
        if builds
            .get(&name)
            .is_some_and(|held| Arc::ptr_eq(held, &lock))
            && Arc::strong_count(&lock) <= 2
        {
            builds.remove(&name);
        }
    }
    built
}

/// Builds the view into the cache entry `name` under `dir`.
async fn build(
    dir: &Path,
    name: &str,
    backend: &dyn StorageBackend,
    view: ViewKey<'_>,
    size: u64,
) -> Result<CachedView, ViewError> {
    tokio::fs::create_dir_all(dir).await?;
    let stem = format!(".{name}.{:016x}", rand::random::<u64>());
    let scratch = dir.join(format!("{stem}.boxes"));
    let header = dir.join(format!("{stem}.head"));
    let source = BackendFile {
        backend,
        key: view.key,
    };
    let built = bookclerk_media::pool()
        .stream_view(size, &source, view.track, &scratch, &header)
        .await;
    let range = match built {
        Ok(range) => range,
        Err(err) => {
            let _ = tokio::fs::remove_file(&header).await;
            return Err(err.into());
        }
    };
    let dir = dir.to_path_buf();
    let name = name.to_owned();
    bookclerk_config::task::spawn_blocking(move || keep(&dir, &name, &header, range))
        .await
        .map_err(std::io::Error::other)?
}

/// Writes the entry `name` (the range, then the header at `header`) into
/// `dir` through a temporary file renamed into place, then trims the
/// cache to [`CACHE_BUDGET_BYTES`].
fn keep(dir: &Path, name: &str, header: &Path, range: ViewRange) -> Result<CachedView, ViewError> {
    use std::io::Write as _;
    let staged = header.with_extension("entry");
    let written = (|| -> std::io::Result<u64> {
        let mut out = std::fs::File::create(&staged)?;
        out.write_all(&range.source_start.to_be_bytes())?;
        out.write_all(&range.source_len.to_be_bytes())?;
        let mut input = std::fs::File::open(header)?;
        let copied = std::io::copy(&mut input, &mut out)?;
        out.sync_all()?;
        Ok(copied)
    })();
    let _ = std::fs::remove_file(header);
    let header_len = match written {
        Ok(len) => len,
        Err(err) => {
            let _ = std::fs::remove_file(&staged);
            return Err(err.into());
        }
    };
    let path = dir.join(name);
    let _publishing = PUBLISHING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Err(err) = std::fs::rename(&staged, &path) {
        let _ = std::fs::remove_file(&staged);
        return Err(err.into());
    }
    // Opened before any trim can remove it.
    let file = std::fs::File::open(&path)?;
    trim(dir, CACHE_BUDGET_BYTES, &path);
    Ok(CachedView {
        path,
        file: Arc::new(tokio::sync::Mutex::new(tokio::fs::File::from_std(file))),
        header_len,
        range,
    })
}

/// Removes the oldest views in `dir` until the rest fit `budget` bytes,
/// never `keep` (the entry just written). Temporary files and files that
/// are not views are left alone.
fn trim(dir: &Path, budget: u64, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut views: Vec<(SystemTime, u64, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.path().extension().and_then(|ext| ext.to_str()) == Some(VIEW_EXTENSION)
                && !entry.file_name().to_string_lossy().starts_with('.')
        })
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            Some((meta.modified().ok()?, meta.len(), entry.path()))
        })
        .collect();
    let mut total: u64 = views.iter().map(|(_, len, _)| len).sum();
    views.sort_by_key(|(modified, _, _)| *modified);
    for (_, len, path) in views {
        if total <= budget {
            break;
        }
        if path != keep && std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

/// A JSON refusal.
fn refusal(code: StatusCode, error: &'static str) -> Response {
    (code, Json(ErrorMessage::new(error))).into_response()
}

/// Reads `len` bytes of the header from the cache entry, from `offset`
/// into the header.
async fn header_part(view: &CachedView, offset: u64, len: u64) -> std::io::Result<Vec<u8>> {
    let mut file = view.file.lock().await;
    file.seek(std::io::SeekFrom::Start(PREFIX_BYTES + offset))
        .await?;
    let wanted = usize::try_from(len).map_err(std::io::Error::other)?;
    let mut bytes = vec![0; wanted];
    file.read_exact(&mut bytes).await?;
    Ok(bytes)
}

/// A view read a range at a time, for the media worker: the header part from
/// the cache, the media part from the destination.
pub struct ViewFile {
    /// The view.
    pub view: CachedView,
    /// The stored file it is a view of.
    pub stored: StoredFile,
}

impl RangeSource for ViewFile {
    async fn read_range(&self, span: ByteSpan) -> std::io::Result<Vec<u8>> {
        let end = span
            .offset
            .checked_add(span.len)
            .filter(|&end| end <= self.view.len())
            .ok_or_else(|| std::io::Error::other("a range past the view's end"))?;
        let header_len = self.view.header_len;
        let mut bytes = if span.offset < header_len {
            header_part(&self.view, span.offset, end.min(header_len) - span.offset).await?
        } else {
            Vec::new()
        };
        let media_from = span.offset.max(header_len);
        if end > media_from {
            let media = ByteSpan {
                offset: self.view.range.source_start + (media_from - header_len),
                len: end - media_from,
            };
            bytes.extend(self.stored.read_range(media).await?);
        }
        Ok(bytes)
    }
}

/// Streams `view` of the file at `key` on `destination`, whole or the one
/// byte range a `Range` header asks for, as [`crate::stored_files::serve_file`]
/// streams a whole file: the header part from the cache, the media part
/// from the destination.
///
/// # Returns
///
/// 200 or 206 with the bytes; 416 `range_not_satisfiable` with the view's
/// size in `Content-Range`; or 503 `unavailable` when the cache or the
/// destination cannot be read.
pub async fn serve_view(
    destination: &dyn StorageBackend,
    key: &str,
    view: &CachedView,
    range: Option<&HeaderValue>,
    content_type: HeaderValue,
) -> Response {
    let unavailable = || refusal(StatusCode::SERVICE_UNAVAILABLE, "unavailable");
    let size = view.len();
    let range = range
        .and_then(|value| value.to_str().ok())
        .map_or(CopyRange::Whole, |value| parse_copy_range(value, size));
    let (status, offset, length) = match range {
        CopyRange::Whole => (StatusCode::OK, 0, size),
        CopyRange::Part { offset, length } => (StatusCode::PARTIAL_CONTENT, offset, length),
        CopyRange::Unsatisfiable => {
            let mut response = refusal(StatusCode::RANGE_NOT_SATISFIABLE, "range_not_satisfiable");
            if let Ok(value) = HeaderValue::from_str(&format!("bytes */{size}")) {
                response.headers_mut().insert(header::CONTENT_RANGE, value);
            }
            return response;
        }
    };
    let end = offset.saturating_add(length);
    let head = if offset < view.header_len {
        match header_part(view, offset, end.min(view.header_len) - offset).await {
            Ok(bytes) => bytes,
            Err(err) => {
                tracing::warn!(error = %err, "could not read a kept stream view");
                return unavailable();
            }
        }
    } else {
        Vec::new()
    };
    let media_from = offset.max(view.header_len);
    let media = if end > media_from {
        let read = ByteRange {
            offset: view.range.source_start + (media_from - view.header_len),
            length: Some(end - media_from),
        };
        match destination.get_stream(key, Some(read)).await {
            Ok((_, reader)) => Some(reader),
            Err(err) => {
                tracing::warn!(error = %err, "could not read a stored file");
                return unavailable();
            }
        }
    } else {
        None
    };
    let head = futures::stream::iter(
        head.chunks(CHUNK_BYTES)
            .map(|chunk| Ok::<_, std::io::Error>(Bytes::copy_from_slice(chunk)))
            .collect::<Vec<_>>(),
    );
    let body = match media {
        Some(reader) => {
            use futures::StreamExt as _;
            Body::from_stream(head.chain(chunks_of(reader)))
        }
        None => Body::from_stream(head),
    };
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, content_type);
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    if status == StatusCode::PARTIAL_CONTENT {
        let text = format!("bytes {offset}-{}/{size}", end - 1);
        if let Ok(value) = HeaderValue::from_str(&text) {
            headers.insert(header::CONTENT_RANGE, value);
        }
    }
    response
}

/// The bytes of `reader` to its end, a chunk at a time.
fn chunks_of(
    reader: std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>,
) -> impl futures::Stream<Item = std::io::Result<Bytes>> {
    futures::stream::unfold(Some(reader), |state| async move {
        let mut reader = state?;
        let mut chunk = vec![0u8; CHUNK_BYTES];
        match reader.read(&mut chunk).await {
            Ok(0) => None,
            Ok(read) => {
                chunk.truncate(read);
                Some((Ok(Bytes::from(chunk)), Some(reader)))
            }
            // The connection ends short of the stated length, which the
            // player sees as a failed read.
            Err(err) => Some((Err(err), None)),
        }
    })
}

/// The stored file's size, or the 503 a request gets when the
/// destination does not hold it or cannot be asked.
///
/// # Errors
///
/// [`ViewError::Unavailable`].
pub async fn stored_size(destination: &dyn StorageBackend, key: &str) -> Result<u64, ViewError> {
    match destination.head(key).await {
        Ok(Some(probe)) => Ok(probe.size),
        Ok(None) => Err(ViewError::Unavailable(
            "the destination does not hold it".into(),
        )),
        Err(err) => Err(ViewError::Unavailable(err.to_string())),
    }
}

#[cfg(test)]
#[path = "stream_views_tests.rs"]
mod tests;
