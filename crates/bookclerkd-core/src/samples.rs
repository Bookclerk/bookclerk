//! The sample service behind the book sample routes: it signs store
//! sample URLs into same-origin paths and keeps encoded samples in
//! `cache/samples/` ([`SampleService`]). The routes, and what they promise,
//! are documented on the daemon module that serves them.

use std::collections::HashMap;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use axum::http::StatusCode;
use axum::Json;
use bookclerk_cover::token::{self, is_coverable, TokenKey};
use bookclerk_library::COPY_RUNTIME_TOLERANCE_MS;
use bookclerk_media::{ByteSpan, MediaError, RangeSource, SampleCodec, SampleStream};
use bookclerk_storage::{ByteRange, StorageBackend};
use futures::{Stream, StreamExt};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;

use crate::http_error::ErrorMessage;

/// Where the API mounts store sample paths.
pub(crate) const ROUTE_PREFIX: &str = "/api/samples";

/// How long an edition's sample runs: five minutes, as stores' samples
/// usually do.
#[doc(hidden)]
pub const SAMPLE_LENGTH_MS: u64 = 5 * 60 * 1000;

/// A first chapter shorter than this (three minutes) is taken for opening
/// credits, and an edition's sample starts at the second chapter instead.
pub(crate) const OPENING_MAX_MS: u64 = 3 * 60 * 1000;

/// Bytes `cache/samples/` may hold before the least recently served
/// samples are removed (256 MiB, about a hundred samples).
pub(crate) const CACHE_BUDGET_BYTES: u64 = 256 * 1024 * 1024;

/// File holding this node's sample token key inside the cache directory.
const KEY_FILE: &str = "token.key";

/// Extension of a cached sample, whatever its format (the format is part
/// of the name's digest).
const SAMPLE_EXTENSION: &str = "sample";

/// The browser cache header of an edition's sample: the person's right to
/// it can end at any time, so no browser keeps it.
#[doc(hidden)]
pub const EDITION_CACHE_CONTROL: &str = "no-store";

/// The browser cache header of a store sample: a path always names the
/// same sample.
#[doc(hidden)]
pub const STORE_CACHE_CONTROL: &str = "private, max-age=86400";

/// An error answer of these routes: status and JSON message.
#[doc(hidden)]
pub type SampleError = (StatusCode, Json<ErrorMessage>);

/// The error answer `status` with `message`.
#[doc(hidden)]
pub fn refuse(status: StatusCode, message: &str) -> SampleError {
    (status, Json(ErrorMessage::new(message)))
}

/// Why a sample could not be made.
#[derive(Debug, Clone, PartialEq, Eq)]
#[doc(hidden)]
pub enum SampleFailure {
    /// Nothing on this node can make it right now: no confined worker, no
    /// `mediaDownload` plugin, or storage that did not answer.
    Unavailable(String),
    /// The audio could not be fetched or decoded.
    Refused(String),
}

impl SampleFailure {
    /// The route's answer for this failure (logged here, never sent).
    pub fn answer(&self, route: &str) -> SampleError {
        match self {
            Self::Unavailable(detail) => {
                tracing::warn!(route, detail = %detail, "no sample could be made");
                refuse(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
            }
            Self::Refused(detail) => {
                tracing::info!(route, detail = %detail, "sample refused");
                refuse(StatusCode::UNPROCESSABLE_ENTITY, "no_sample")
            }
        }
    }
}

impl From<MediaError> for SampleFailure {
    fn from(err: MediaError) -> Self {
        match err {
            MediaError::Native(_) | MediaError::Mp4(_) | MediaError::Tags(_) => {
                Self::Refused(err.to_string())
            }
            MediaError::Worker { .. }
            | MediaError::NotIsolated { .. }
            | MediaError::InputMissing(_)
            | MediaError::OutputMissing(_)
            | MediaError::Cover(_)
            | MediaError::Archive(_)
            | MediaError::Io(_)
            | MediaError::Other(_) => Self::Unavailable(err.to_string()),
        }
    }
}

/// The request deadline of the sample routes: the media worker's own limit
/// ([`bookclerk_media::SAMPLE_TIMEOUT`]) plus time for the download before
/// it and the cache write after it.
pub(crate) const ROUTE_BUDGET: std::time::Duration =
    bookclerk_media::SAMPLE_TIMEOUT.saturating_add(std::time::Duration::from_secs(30));

/// Whether `path` is one of the sample routes that cut audio
/// (`/api/samples/{token}` or `/api/library/editions/{id}/sample`).
///
/// # Arguments
///
/// * `path` - A request path, without its query.
pub(crate) fn is_sample_path(path: &str) -> bool {
    if let Some(token) = path
        .strip_prefix(ROUTE_PREFIX)
        .and_then(|rest| rest.strip_prefix('/'))
    {
        return !token.is_empty() && !token.contains('/');
    }
    path.strip_prefix("/api/library/editions/")
        .and_then(|rest| rest.strip_suffix("/sample"))
        .is_some_and(|id| !id.is_empty() && !id.contains('/'))
}

/// The encoded bytes of a sample being made, in order; an error ends it.
#[doc(hidden)]
pub type SampleChunks =
    Pin<Box<dyn Stream<Item = Result<Vec<u8>, SampleFailure>> + Send + 'static>>;

/// A sample being made: its size when known before it is encoded, and
/// its bytes in order.
#[doc(hidden)]
pub struct SampleCut {
    /// The sample's size in bytes, stated before it is encoded
    /// ([`SampleStream::byte_len`]); `None` when the source stated no duration.
    pub len: Option<u64>,
    /// The encoded bytes; the stream holds to `len` or ends in an error.
    pub chunks: SampleChunks,
}

/// A sample to answer with.
#[doc(hidden)]
pub enum SampleBody {
    /// The whole sample, from the cache.
    Whole(Vec<u8>),
    /// The sample as it is made, shared by every request for it meanwhile.
    Live(Arc<LiveSample>),
}

impl SampleBody {
    /// The `Content-Type` of this sample, asked for in `codec`: a source
    /// that states no duration is sampled in MP3 instead
    /// ([`SampleCodec::content_type_of`]).
    pub fn content_type(&self, codec: SampleCodec) -> &'static str {
        match self {
            Self::Whole(bytes) => codec.content_type_of(bytes),
            // Holds its first bytes before anyone is answered with it.
            Self::Live(live) => {
                let bytes = live.bytes.lock().unwrap_or_else(PoisonError::into_inner);
                codec.content_type_of(&bytes)
            }
        }
    }
}

/// A worker's cut as a [`SampleCut`].
#[doc(hidden)]
pub fn worker_chunks(stream: SampleStream) -> SampleCut {
    SampleCut {
        len: stream.byte_len(),
        chunks: Box::pin(futures::stream::unfold(stream, |mut stream| async move {
            let next = stream.next_bytes().await?;
            Some((next.map_err(SampleFailure::from), stream))
        })),
    }
}

/// How far a [`LiveSample`] has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LiveProgress {
    /// This many bytes are encoded so far; more may follow.
    Encoding(usize),
    /// The sample is whole at this many bytes.
    Done(usize),
    /// The cut failed after this many bytes; no more follow.
    Failed(usize),
}

impl LiveProgress {
    /// Bytes encoded so far.
    fn bytes(self) -> usize {
        match self {
            Self::Encoding(bytes) | Self::Done(bytes) | Self::Failed(bytes) => bytes,
        }
    }
}

/// A sample while it is being encoded: the bytes so far, shared by every
/// request for it. A request reads any byte range of it, waiting only
/// until those bytes are encoded, so a player can seek in a sample that is
/// still being cut.
#[doc(hidden)]
pub struct LiveSample {
    /// The sample's size, when it was stated before the cut.
    len: Option<u64>,
    /// The bytes encoded so far.
    bytes: Mutex<Vec<u8>>,
    /// How far the cut has come; readers wait on its changes.
    progress: tokio::sync::watch::Sender<LiveProgress>,
}

impl LiveSample {
    /// An empty sample of `len` bytes, when known.
    fn new(len: Option<u64>) -> Self {
        Self {
            len,
            bytes: Mutex::default(),
            progress: tokio::sync::watch::Sender::new(LiveProgress::Encoding(0)),
        }
    }

    /// The sample's size in bytes, when it was stated before the cut.
    pub fn byte_len(&self) -> Option<u64> {
        self.len
    }

    /// Adds encoded bytes and wakes the readers waiting for them.
    fn push(&self, part: &[u8]) {
        let total = {
            let mut bytes = self.bytes.lock().unwrap_or_else(PoisonError::into_inner);
            bytes.extend_from_slice(part);
            bytes.len()
        };
        self.progress.send_replace(LiveProgress::Encoding(total));
    }

    /// Marks the sample whole or failed, waking every reader.
    fn end(&self, ok: bool) {
        let total = self.progress.borrow().bytes();
        self.progress.send_replace(if ok {
            LiveProgress::Done(total)
        } else {
            LiveProgress::Failed(total)
        });
    }

    /// The whole sample, once it is done.
    fn whole(&self) -> Vec<u8> {
        self.bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Bytes `offset..offset + length` of the sample, handed out as they
    /// are encoded; `length` of `None` reads to the end.
    ///
    /// The stream ends with an error when the cut fails, or ends before
    /// the range does.
    pub fn read(
        self: Arc<Self>,
        offset: u64,
        length: Option<u64>,
    ) -> impl Stream<Item = std::io::Result<Vec<u8>>> + Send + 'static {
        let start = usize::try_from(offset).unwrap_or(usize::MAX);
        let stop = length
            .and_then(|length| usize::try_from(offset.saturating_add(length)).ok())
            .unwrap_or(usize::MAX);
        let progress = self.progress.subscribe();
        futures::stream::unfold(
            (self, progress, start),
            move |(sample, mut progress, at)| async move {
                loop {
                    if at >= stop {
                        return None;
                    }
                    let now = *progress.borrow_and_update();
                    let have = now.bytes().min(stop);
                    if have > at {
                        let part = sample
                            .bytes
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .get(at..have)
                            .map(<[u8]>::to_vec)
                            .unwrap_or_default();
                        return Some((Ok(part), (sample, progress, have)));
                    }
                    match now {
                        LiveProgress::Encoding(_) => {
                            if progress.changed().await.is_err() {
                                return Some((
                                    Err(std::io::Error::other("the sample was dropped")),
                                    (sample, progress, usize::MAX),
                                ));
                            }
                        }
                        // Read to the end of a sample of unstated size.
                        LiveProgress::Done(_) if stop == usize::MAX => return None,
                        LiveProgress::Done(_) | LiveProgress::Failed(_) => {
                            return Some((
                                Err(std::io::Error::other("the sample failed")),
                                (sample, progress, usize::MAX),
                            ));
                        }
                    }
                }
            },
        )
    }
}

/// Signs store sample URLs into same-origin paths and keeps encoded
/// samples.
#[doc(hidden)]
pub struct SampleService {
    /// `cache/samples`, or `None` for a service that keeps nothing.
    dir: Option<PathBuf>,
    /// Signs and opens store sample tokens; never leaves this node.
    key: TokenKey,
    /// One lock per sample being made, so concurrent requests for it wait
    /// for one worker instead of starting several.
    flights: Arc<Flights>,
    /// Held while a sample is renamed into the cache and the cache trimmed,
    /// so two writes never trim from the same stale listing.
    publishing: Arc<Mutex<()>>,
    /// Bytes the cache may hold.
    budget: u64,
    /// Samples being made, by cache file name: a request for one of them
    /// reads it as it is encoded instead of waiting for it to be kept.
    live: Arc<Mutex<HashMap<String, Arc<LiveSample>>>>,
}

impl SampleService {
    /// A service caching under `dir`, with the token key kept there.
    ///
    /// # Errors
    ///
    /// The I/O error when the directory or the key cannot be created or
    /// read.
    pub fn open(dir: PathBuf) -> std::io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let key = crate::covers::load_or_create_key(&dir.join(KEY_FILE))?;
        Ok(Self {
            dir: Some(dir),
            key,
            flights: Arc::default(),
            publishing: Arc::default(),
            budget: CACHE_BUDGET_BYTES,
            live: Arc::default(),
        })
    }

    /// A service that signs paths and makes samples but keeps none. Used
    /// when the cache directory cannot be created, and by tests.
    pub fn detached() -> Self {
        Self {
            dir: None,
            key: crate::covers::random_key(),
            flights: Arc::default(),
            publishing: Arc::default(),
            budget: CACHE_BUDGET_BYTES,
            live: Arc::default(),
        }
    }

    /// The same-origin path of a store's sample URL.
    ///
    /// # Returns
    ///
    /// `None` for anything but an absolute `https` URL with a host, or one
    /// over 2048 bytes.
    pub fn path_for(&self, url: &str) -> Option<String> {
        let url = url.trim();
        if !is_coverable(url) {
            return None;
        }
        let token = token::sign(&self.key, url)?;
        Some(format!("{ROUTE_PREFIX}/{token}"))
    }

    /// The store sample URL a token names, when this node issued it.
    pub fn open_token(&self, token: &str) -> Option<String> {
        token::open(&self.key, token)
    }

    /// The sample `cache_key` names: the cached copy, or a new one from
    /// `make`, answered as it is made and kept for next time.
    ///
    /// The answer waits for the first bytes, so a sample that cannot be
    /// made at all fails here with a status. After that the bytes are
    /// handed on as they come; the cut runs to its end, and is kept, even
    /// when the listener stops reading. A cut that fails part way ends the
    /// answer with an error and keeps nothing. Requests for the same sample
    /// meanwhile share the cut ([`LiveSample`]), so each reads the range it
    /// asks for as soon as those bytes are encoded.
    ///
    /// # Errors
    ///
    /// What `make` returns, what the cut returns before its first bytes,
    /// and [`SampleFailure::Refused`] for a sample with no bytes.
    pub async fn sample<F, Fut>(
        &self,
        cache_key: &str,
        make: F,
    ) -> Result<SampleBody, SampleFailure>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<SampleCut, SampleFailure>>,
    {
        let name = format!(
            "{}.{SAMPLE_EXTENSION}",
            hex::encode(Sha256::digest(cache_key.as_bytes()))
        );
        let path = self.dir.as_ref().map(|dir| dir.join(&name));
        if let Some(bytes) = cached(path.as_deref()).await {
            return Ok(SampleBody::Whole(bytes));
        }
        if let Some(live) = self.live_sample(&name) {
            return Ok(SampleBody::Live(live));
        }
        let flight = self.board(&name).await;
        // Another request may have made it while this one waited.
        if let Some(bytes) = cached(path.as_deref()).await {
            return Ok(SampleBody::Whole(bytes));
        }
        let SampleCut { len, mut chunks } = make().await?;
        let first = match chunks.next().await {
            Some(Ok(bytes)) => bytes,
            Some(Err(failure)) => return Err(failure),
            None => return Err(SampleFailure::Refused("the sample is empty".into())),
        };
        let live = Arc::new(LiveSample::new(len));
        live.push(&first);
        self.live
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(name.clone(), Arc::clone(&live));
        let dir = self.dir.clone();
        let budget = self.budget;
        let publishing = Arc::clone(&self.publishing);
        let registry = Arc::clone(&self.live);
        let making = Arc::clone(&live);
        bookclerk_config::task::spawn(async move {
            // Listeners that left change nothing: the cut goes on for the
            // cache.
            let mut failed = false;
            while let Some(next) = chunks.next().await {
                match next {
                    Ok(bytes) => making.push(&bytes),
                    Err(failure) => {
                        tracing::info!(failure = ?failure, "a sample failed part way");
                        failed = true;
                        break;
                    }
                }
            }
            drop(chunks);
            making.end(!failed);
            if !failed {
                if let Some(dir) = dir {
                    // The write owns the sample's lock until the file is in
                    // place (or the write failed), so a waiter never cuts
                    // the same sample again.
                    keep(&dir, &name, &making.whole(), budget, publishing, flight).await;
                }
            }
            // Kept (or failed): later requests read the cache, or cut again.
            let mut live = registry.lock().unwrap_or_else(PoisonError::into_inner);
            if live
                .get(&name)
                .is_some_and(|held| Arc::ptr_eq(held, &making))
            {
                live.remove(&name);
            }
        });
        Ok(SampleBody::Live(live))
    }

    /// The sample `name` while it is being made, if it is.
    fn live_sample(&self, name: &str) -> Option<Arc<LiveSample>> {
        self.live
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(name)
            .cloned()
    }

    /// This request's share of the lock of `name`, registering the lock
    /// when no other request holds it.
    fn ticket(&self, name: &str) -> FlightTicket {
        let mut flights = self.flights.lock().unwrap_or_else(PoisonError::into_inner);
        let lock = Arc::clone(flights.entry(name.to_owned()).or_default());
        FlightTicket {
            flights: Arc::clone(&self.flights),
            name: name.to_owned(),
            lock,
        }
    }

    /// Takes a share of the lock of `name` and waits until this request
    /// holds it.
    async fn board(&self, name: &str) -> Flight {
        let ticket = self.ticket(name);
        let guard = Arc::clone(&ticket.lock).lock_owned().await;
        Flight {
            _guard: guard,
            _ticket: ticket,
        }
    }
}

/// The locks of samples being made, by cache file name.
type Flights = Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>;

/// A request holding a sample's lock. It owns everything it needs, so the
/// cache write can carry it onto its blocking task and release it there.
struct Flight {
    /// The held lock. Declared first, so it drops before the ticket and
    /// the ticket sees only the shares still outstanding.
    _guard: tokio::sync::OwnedMutexGuard<()>,
    /// This request's share, which removes the lock once it is the last.
    _ticket: FlightTicket,
}

/// One request's share of a sample's lock. Dropping it, when the request
/// finishes or is cancelled while it waits, releases the share and removes
/// the lock once no request holds one.
struct FlightTicket {
    /// The service's locks by sample name.
    flights: Arc<Flights>,
    /// The sample's cache file name.
    name: String,
    /// This request's clone of the lock.
    lock: Arc<tokio::sync::Mutex<()>>,
}

impl Drop for FlightTicket {
    /// Releases the share under the map's lock. Clones are taken and
    /// released only under it, so the count read here is exact: two
    /// requests ending together see each other, and the last one removes
    /// the entry, only if the map still holds this same lock.
    fn drop(&mut self) {
        let mut flights = self.flights.lock().unwrap_or_else(PoisonError::into_inner);
        let lock = std::mem::replace(&mut self.lock, Arc::new(tokio::sync::Mutex::new(())));
        // The map's reference plus this request's.
        let last = Arc::strong_count(&lock) <= 2;
        if last
            && flights
                .get(&self.name)
                .is_some_and(|kept| Arc::ptr_eq(kept, &lock))
        {
            flights.remove(&self.name);
        }
        drop(lock);
        drop(flights);
    }
}

/// Writes a sample into the cache (a temporary file renamed into place),
/// then trims the cache to `budget` bytes. The work runs on its own
/// blocking task, so a request dropped mid-write still renames or removes
/// its temporary file. Failures are logged: the sample is served either
/// way.
///
/// # Arguments
///
/// * `publishing` - Held around the rename and the trim, so concurrent
///   writes of different samples trim one after another, each from a
///   fresh listing.
/// * `flight` - The sample's own lock and this request's share of it,
///   released only once the file is in place or the write failed; a
///   request waiting on it then finds the file or makes it itself, and the
///   last share removes the lock.
async fn keep(
    dir: &std::path::Path,
    name: &str,
    bytes: &[u8],
    budget: u64,
    publishing: Arc<Mutex<()>>,
    flight: Flight,
) {
    let dir = dir.to_path_buf();
    let name = name.to_owned();
    let bytes = bytes.to_vec();
    let _ = bookclerk_config::task::spawn_blocking(move || {
        let _flight = flight;
        let staged = dir.join(format!(".{name}.{:016x}", rand::random::<u64>()));
        if let Err(err) = std::fs::write(&staged, &bytes) {
            let _ = std::fs::remove_file(&staged);
            tracing::warn!(error = %err, "could not keep a sample");
            return;
        }
        let _publishing = publishing.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(err) = std::fs::rename(&staged, dir.join(&name)) {
            let _ = std::fs::remove_file(&staged);
            tracing::warn!(error = %err, "could not keep a sample");
            return;
        }
        trim(&dir, budget);
    })
    .await;
}

/// The cached sample at `path`, when there is a cache and it holds one.
async fn cached(path: Option<&std::path::Path>) -> Option<Vec<u8>> {
    read_cached(path?).await
}

/// Reads a cached sample and marks it served (its modification time), or
/// `None` when there is none.
async fn read_cached(path: &std::path::Path) -> Option<Vec<u8>> {
    let bytes = tokio::fs::read(path).await.ok()?;
    let touched = path.to_path_buf();
    // Best effort: an entry not marked is only evicted sooner.
    let _ = bookclerk_config::task::spawn_blocking(move || {
        std::fs::File::options()
            .write(true)
            .open(&touched)
            .and_then(|file| file.set_modified(SystemTime::now()))
    })
    .await;
    Some(bytes)
}

/// Removes the least recently served samples in `dir` until the rest fit
/// `budget` bytes. Files that are not samples are left alone.
fn trim(dir: &std::path::Path, budget: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut samples: Vec<(SystemTime, u64, PathBuf)> = entries
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.path().extension().and_then(|ext| ext.to_str()) == Some(SAMPLE_EXTENSION)
                && !entry.file_name().to_string_lossy().starts_with('.')
        })
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            Some((meta.modified().ok()?, meta.len(), entry.path()))
        })
        .collect();
    let mut total: u64 = samples.iter().map(|(_, len, _)| len).sum();
    samples.sort_by_key(|(modified, _, _)| *modified);
    for (_, len, path) in samples {
        if total <= budget {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

/// A file on a destination, read one range at a time for the media worker.
#[doc(hidden)]
pub struct StoredFile {
    /// The destination holding it.
    pub backend: Box<dyn StorageBackend>,
    /// Its storage key there.
    pub key: String,
}

impl RangeSource for StoredFile {
    async fn read_range(&self, span: ByteSpan) -> std::io::Result<Vec<u8>> {
        let (_, reader) = self
            .backend
            .get_stream(
                &self.key,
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

/// How far a [`Downloading`] body has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arrival {
    /// This many bytes so far, more to come.
    Receiving(u64),
    /// All of it: this many bytes.
    Done(u64),
    /// The download failed after this many bytes.
    Failed(u64),
}

/// How far ahead of the download a read must start to be fetched on its
/// own: nearer ones arrive sooner by waiting.
const AHEAD_BYTES: u64 = 512 * 1024;

/// Bytes fetched ahead at a time, or the rest of the body when it is
/// shorter: the index at the end of an MP4 is read whole in one request. A
/// longer read waits for the download, so that with [`AHEAD_FETCHES`] what
/// the host holds beside it stays small.
const AHEAD_FETCH_BYTES: u64 = 1024 * 1024;

/// Most ranges fetched ahead for one body. The worker that asks for them
/// decodes untrusted bytes, so what it can ask of a store is bounded.
const AHEAD_FETCHES: usize = 4;

/// Fetches one range of a body out of turn; `None` when that is not
/// possible (the server sends no ranges, or the request failed).
pub type FetchAhead =
    Arc<dyn Fn(ByteSpan) -> futures::future::BoxFuture<'static, Option<Vec<u8>>> + Send + Sync>;

/// What a [`Downloading`] body fetched ahead of its download.
struct Ahead {
    /// The body's size.
    size: u64,
    /// Fetches one range.
    fetch: FetchAhead,
    /// What was fetched so far; held while one range is on its way, so the
    /// next read may find its bytes in it.
    fetched: tokio::sync::Mutex<Fetched>,
}

/// The ranges an [`Ahead`] has fetched.
#[derive(Default)]
struct Fetched {
    /// Each range that arrived.
    ranges: Vec<FetchedRange>,
    /// How many ranges were asked for, those that failed included.
    asked: usize,
}

/// One range fetched ahead.
struct FetchedRange {
    /// Offset of its first byte in the body.
    start: u64,
    /// Its bytes.
    bytes: Vec<u8>,
}

impl FetchedRange {
    /// The bytes of `offset..end`, or `None` when the range does not hold
    /// them all.
    fn read(&self, offset: u64, end: u64) -> Option<Vec<u8>> {
        let from = usize::try_from(offset.checked_sub(self.start)?).ok()?;
        let to = usize::try_from(end.checked_sub(self.start)?).ok()?;
        self.bytes.get(from..to).map(<[u8]>::to_vec)
    }
}

impl Ahead {
    /// The bytes of `offset..end`, from a range fetched before or from one
    /// fetched now.
    ///
    /// # Returns
    ///
    /// `None` when they cannot be fetched: the read then waits for the
    /// download itself.
    async fn read(&self, offset: u64, end: u64) -> Option<Vec<u8>> {
        let mut fetched = self.fetched.lock().await;
        let held = fetched.ranges.iter().find_map(|r| r.read(offset, end));
        if let Some(bytes) = held {
            return Some(bytes);
        }
        let wanted = end.checked_sub(offset)?;
        if wanted > AHEAD_FETCH_BYTES || end > self.size || fetched.asked >= AHEAD_FETCHES {
            return None;
        }
        fetched.asked += 1;
        let len = AHEAD_FETCH_BYTES.min(self.size - offset);
        let bytes = (self.fetch)(ByteSpan { offset, len }).await?;
        if u64::try_from(bytes.len()).ok() != Some(len) {
            return None;
        }
        let range = FetchedRange {
            start: offset,
            bytes,
        };
        let bytes = range.read(offset, end);
        fetched.ranges.push(range);
        bytes
    }
}

/// A store's sample still downloading, read by the media worker as its
/// bytes arrive: a range waits until the download has passed its end, or,
/// far ahead of the download, is fetched on its own when it can be
/// ([`Downloading::fetching_ahead`]). An MP4 may keep its index behind its
/// audio, which would otherwise start only once all of it had arrived.
///
/// The bytes are untrusted, like every download; the worker only decodes
/// them.
#[doc(hidden)]
#[derive(Clone)]
pub struct Downloading {
    /// The bytes so far.
    bytes: Arc<Mutex<Vec<u8>>>,
    /// How far the download has come.
    arrival: tokio::sync::watch::Receiver<Arrival>,
    /// Reads far ahead of the download, when they can be fetched.
    ahead: Option<Arc<Ahead>>,
}

/// The writing end of a [`Downloading`] body.
#[doc(hidden)]
pub struct DownloadFeed {
    /// The bytes so far, shared with the readers.
    bytes: Arc<Mutex<Vec<u8>>>,
    /// Tells readers how far the download has come.
    arrival: tokio::sync::watch::Sender<Arrival>,
    /// The size the body may not pass.
    limit: u64,
}

impl Downloading {
    /// A body of at most `limit` bytes, and the end that feeds it.
    #[must_use]
    pub fn new(limit: u64) -> (Self, DownloadFeed) {
        let bytes = Arc::new(Mutex::new(Vec::new()));
        let (arrival, receiver) = tokio::sync::watch::channel(Arrival::Receiving(0));
        (
            Self {
                bytes: Arc::clone(&bytes),
                arrival: receiver,
                ahead: None,
            },
            DownloadFeed {
                bytes,
                arrival,
                limit,
            },
        )
    }

    /// Lets reads far ahead of the download be fetched on their own.
    ///
    /// # Arguments
    ///
    /// * `size` - The body's size, as its server states it.
    /// * `fetch` - Fetches one range of the same body.
    #[must_use]
    pub fn fetching_ahead(mut self, size: u64, fetch: FetchAhead) -> Self {
        self.ahead = Some(Arc::new(Ahead {
            size,
            fetch,
            fetched: tokio::sync::Mutex::default(),
        }));
        self
    }

    /// The bytes of `offset..end` fetched ahead of the download.
    ///
    /// # Returns
    ///
    /// Never finishes when they are near enough to wait for, or cannot be
    /// fetched: the caller waits for the download beside it.
    async fn read_ahead(&self, offset: u64, end: u64) -> Vec<u8> {
        let arrived = match *self.arrival.borrow() {
            Arrival::Receiving(len) => Some(len),
            Arrival::Done(_) | Arrival::Failed(_) => None,
        };
        let far = arrived.is_some_and(|len| offset > len.saturating_add(AHEAD_BYTES));
        let bytes = match &self.ahead {
            Some(ahead) if far => ahead.read(offset, end).await,
            Some(_) | None => None,
        };
        match bytes {
            Some(bytes) => bytes,
            None => std::future::pending().await,
        }
    }

    /// The body's size once it has all arrived.
    ///
    /// # Errors
    ///
    /// The download failed.
    pub async fn finished_len(&self) -> std::io::Result<u64> {
        let mut arrival = self.arrival.clone();
        let done = arrival
            .wait_for(|now| !matches!(now, Arrival::Receiving(_)))
            .await
            .map_err(|_| std::io::Error::other("the download was dropped"))?;
        match *done {
            Arrival::Done(len) => Ok(len),
            Arrival::Receiving(_) | Arrival::Failed(_) => {
                Err(std::io::Error::other("the download failed"))
            }
        }
    }
}

impl DownloadFeed {
    /// Adds the next bytes.
    ///
    /// # Errors
    ///
    /// The body would pass its limit; it is then failed.
    pub fn push(&self, part: &[u8]) -> std::io::Result<()> {
        let mut bytes = self.bytes.lock().unwrap_or_else(PoisonError::into_inner);
        let total = u64::try_from(bytes.len() + part.len()).unwrap_or(u64::MAX);
        if total > self.limit {
            let had = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
            self.arrival.send_replace(Arrival::Failed(had));
            return Err(std::io::Error::other(format!(
                "the download passed its {} bytes",
                self.limit
            )));
        }
        bytes.extend_from_slice(part);
        self.arrival.send_replace(Arrival::Receiving(total));
        Ok(())
    }

    /// Ends the body: whole when `ok`, else failed.
    pub fn end(self, ok: bool) {
        let len = u64::try_from(
            self.bytes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .len(),
        )
        .unwrap_or(u64::MAX);
        let state = if ok && len <= self.limit {
            Arrival::Done(len)
        } else {
            Arrival::Failed(len)
        };
        self.arrival.send_replace(state);
    }
}

impl Drop for DownloadFeed {
    fn drop(&mut self) {
        // A feed dropped without `end` failed the body.
        self.arrival.send_if_modified(|now| match *now {
            Arrival::Receiving(len) => {
                *now = Arrival::Failed(len);
                true
            }
            Arrival::Done(_) | Arrival::Failed(_) => false,
        });
    }
}

impl RangeSource for Downloading {
    async fn read_range(&self, span: ByteSpan) -> std::io::Result<Vec<u8>> {
        let end = span
            .offset
            .checked_add(span.len)
            .ok_or_else(|| std::io::Error::other("span overflows"))?;
        let mut arrival = self.arrival.clone();
        let arrives = arrival.wait_for(|now| match *now {
            Arrival::Receiving(len) => len >= end,
            Arrival::Done(_) | Arrival::Failed(_) => true,
        });
        let reached = tokio::select! {
            biased;
            reached = arrives => {
                reached.map_err(|_| std::io::Error::other("the download was dropped"))?
            }
            bytes = self.read_ahead(span.offset, end) => return Ok(bytes),
        };
        if let Arrival::Failed(len) = *reached {
            if len < end {
                return Err(std::io::Error::other("the download failed"));
            }
        }
        drop(reached);
        let from = usize::try_from(span.offset).map_err(std::io::Error::other)?;
        let to = usize::try_from(end).map_err(std::io::Error::other)?;
        self.bytes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(from..to)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| std::io::Error::other("span outside the download"))
    }
}

/// The starts of an edition's top-level chapters, in order. Nested
/// chapters are left out, so a part's first sub-chapter is not taken for
/// the end of an opening.
#[doc(hidden)]
pub fn top_level_starts(chapters: &[bookclerk_library::Chapter]) -> Vec<u64> {
    chapters
        .iter()
        .filter(|chapter| chapter.depth == 0)
        .map(|chapter| chapter.start_ms)
        .collect()
}

/// Whether a chapter list measured on a `listed_ms` timeline fits a copy
/// running `own_ms`: within [`COPY_RUNTIME_TOLERANCE_MS`], or either time
/// unknown (as the player assumes). A copy off the list's timeline that
/// carries no chapters of its own is sampled from its start.
#[doc(hidden)]
pub fn on_copy_timeline(listed_ms: Option<u64>, own_ms: Option<u64>) -> bool {
    match (listed_ms, own_ms) {
        (Some(listed), Some(own)) => listed.abs_diff(own) <= COPY_RUNTIME_TOLERANCE_MS,
        (None, _) | (_, None) => true,
    }
}

/// Where an edition's sample starts: the second chapter when the first is
/// shorter than [`OPENING_MAX_MS`], else the start.
///
/// # Arguments
///
/// * `chapter_starts` - Top-level chapter starts in milliseconds, in order
///   ([`top_level_starts`]).
#[doc(hidden)]
pub fn sample_start(chapter_starts: &[u64]) -> u64 {
    match chapter_starts {
        [first, second, ..] if second.saturating_sub(*first) < OPENING_MAX_MS => *second,
        _ => 0,
    }
}

#[cfg(test)]
#[path = "samples_tests.rs"]
mod tests;
