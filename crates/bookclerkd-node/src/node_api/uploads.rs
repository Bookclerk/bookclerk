//! The owner's upload endpoint (H-4 design, section 6; decision 4).
//!
//! A branch streams the files of a copy it offered here, one HTTP request
//! per offered file (or, for a file larger than
//! [`bookclerk_node_proto::UPLOAD_PART_BYTES`], one per part, so a relay
//! that caps request bodies passes it), after `copy.offer` (or, for a
//! catalog title, `catalog.offer`) opened the upload on the node socket
//! (`docs/adr/copy-sources.md`):
//!
//! | Request | Answer |
//! |---|---|
//! | `PUT /api/node/v1/uploads/{upload_id}/files/{n}` | 200 `received` |
//! | `POST /api/node/v1/uploads/{upload_id}/commit` | 200 `committed`, or 202 `taking` |
//!
//! Both carry `Authorization: Bookclerk-Upload <token>`, the token the grant
//! sealed to the host's box key. The route sits outside the cookie and
//! operator auth layers (the token is the credential) and runs the
//! transport policy first. Refusals: 401 `unauthorized` (no such upload,
//! wrong or expired token), 421 `misdirected` (another shared node received
//! the grant), 409 `lost` (the job's fence is gone), 422 `refused`.
//!
//! No offered file reaches a destination from here. Each is kept aside in
//! the offer's staging folder on the receiving node (`stage`), its size
//! and SHA-256 checked against the offer and the job's fence re-checked
//! about once a second while it streams; a mismatch, a lost fence or a
//! broken connection leaves nothing staged. The commit then runs this
//! library's own acquire on the staged files (`super::offers::commit`),
//! which names, records and stores every destination's copy itself, and
//! answers `taking` until it ends.
//!
//! An offer aborted after some of its files arrived (its fence lost, a
//! re-sent title superseding it, or the job finished without it) has its
//! staging folder deleted again (`discard_received`). An offer received
//! by another shared node is that node's to clean: this node only logs it.
//!
//! The PUTs of one offered file run one at a time on this node
//! (`lock_file`): a host retrying a file whose first attempt is still
//! streaming waits for it, then is answered from what it recorded.
//!
//! A file sent in parts carries `Content-Range: bytes <first>-<last>/<size>`
//! on each, in order ([`bookclerk_node_proto::parse_upload_range`] accepts
//! exactly one spelling of a part inside the offered file, else 422
//! `invalid_range`). The first part opens the file's write in a task of
//! its own (`PartStream`); each part's request feeds it and answers 200
//! `partial` with the `offset` it needs next, and the last part ends the
//! stream and answers as a whole file does, so the size, digest and fence
//! checks above cover the whole file.
//!
//! An interrupted file resumes from the last byte the write was handed: a
//! part whose request breaks keeps the write open, and an empty `PUT` with
//! `Content-Range: bytes */<size>` answers 200 `partial` with the offset
//! the owner needs (0 when no write is open here). A part that does not
//! start there gets 503 `unavailable`, reason `resume`, with that offset,
//! and the write is kept. A write left without a part for `PART_IDLE` is
//! closed, and a restart of this node closes them all, but the bytes that
//! arrived stay in the offer's staging folder: the next request continues
//! from the length of that file (`kept_bytes`), and what is already there
//! is read again for the digest (`DigestFollower`). Bytes that turn out
//! damaged are dropped and the host is asked for the file from byte 0. A
//! file sent whole (no range) is not resumed: it starts again, discarding
//! what an earlier attempt left. The staging folder goes with its offer,
//! so an upload that ends or is swept leaves nothing.
//!
//! The token is accepted for an hour past its latest extension: each
//! accepted file and each renewal of the job's lease extend it, and only
//! while the fence is live.
//!
//! The token never reaches a log: request tracing logs method and path
//! only, and these handlers log upload and job ids.

use std::collections::BTreeMap;
use std::io;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tracing::Instrument as _;

use axum::body::{Body, Bytes};
use axum::extract::{Path, Request, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use bookclerk_config::{DestinationFilter, PlacementFacts};
use bookclerk_control_plane::{
    abort_job_uploads, abort_upload, authorize_upload, destination_filters,
    load_or_create_node_identity, load_upload, mark_discarded, record_upload_file,
    upload_fence_live, uploads_to_sweep, UploadSession,
};
use bookclerk_library::LibraryStore;
use bookclerk_node_proto::{
    parse_upload_range, UploadAnswer, UploadCommitRequest, UploadPart, UploadRange,
    UPLOAD_AUTH_SCHEME,
};
use futures::StreamExt as _;
use sha2::Digest as _;
use tokio::sync::{mpsc, watch};

use super::check_transport;
use crate::api::AppState;

/// Chunks buffered between a part's request and its file's write.
const CHANNEL_CHUNKS: usize = 8;

/// How often the job's fence is re-checked while a file streams.
const FENCE_CHECK_EVERY: Duration = Duration::from_secs(1);

/// Longest a PUT waits for another attempt at the same file to finish
/// before answering 503 ([`lock_file`]).
const FILE_LOCK_WAIT: Duration = Duration::from_secs(30);

/// Longest the owner keeps a file whose parts are arriving open while it
/// waits for the next part, or for a broken one to resume ([`PartStream`]);
/// past it the file is closed, and a later part opens it again where it
/// stands ([`kept_bytes`]).
const PART_IDLE: Duration = Duration::from_secs(10 * 60);

/// Bytes read at once for the digest of a file continued from disk.
const DIGEST_CHUNK: usize = 256 * 1024;

/// Largest commit body.
const MAX_COMMIT_BODY: usize = 16 * 1024;

// The owner's destinations moved to `bookclerkd-media`, which serves
// playback and uploads from them; the node routes name them here.
#[doc(hidden)]
pub use bookclerkd_media::destinations::{destination_ids, owner_destinations, OwnerDestination};
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use bookclerkd_media::destinations::{
    set_test_destination, set_test_destinations, set_test_intake, TestDestination,
};

/// The stored filters of `destinations`, by destination id
/// ([`destination_filters`]); a destination without one takes every title.
///
/// # Errors
///
/// Returns the read or parse error; the caller fails closed on it rather
/// than writing where a filter said not to.
pub(crate) async fn owner_filters(
    library: &LibraryStore,
    destinations: &[OwnerDestination],
) -> bookclerk_library::Result<BTreeMap<String, DestinationFilter>> {
    let ids = destination_ids(destinations);
    destination_filters(library, ids.iter().map(String::as_str)).await
}

/// True when the destination `id` takes the title `facts` describes under
/// `filters` (no stored filter takes every title).
pub(crate) fn takes(
    filters: &BTreeMap<String, DestinationFilter>,
    id: &str,
    facts: &PlacementFacts,
) -> bool {
    filters.get(id).is_none_or(|filter| filter.accepts(facts))
}

/// An answer with `status`.
pub(super) fn answer(code: StatusCode, status: &str, reason: Option<&str>) -> Response {
    (
        code,
        Json(UploadAnswer {
            status: status.into(),
            reason: reason.map(str::to_string),
            offset: None,
        }),
    )
        .into_response()
}

/// 401 `unauthorized`.
fn unauthorized() -> Response {
    answer(StatusCode::UNAUTHORIZED, "unauthorized", None)
}

/// 409 `lost`.
pub(super) fn lost() -> Response {
    answer(StatusCode::CONFLICT, "lost", None)
}

/// 422 `refused`.
pub(super) fn refused(reason: &str) -> Response {
    answer(StatusCode::UNPROCESSABLE_ENTITY, "refused", Some(reason))
}

/// 503 `unavailable`.
pub(super) fn unavailable() -> Response {
    answer(StatusCode::SERVICE_UNAVAILABLE, "unavailable", None)
}

/// The bearer token of an upload request.
fn bearer(headers: &axum::http::HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    (scheme == UPLOAD_AUTH_SCHEME && !token.is_empty()).then_some(token.trim())
}

/// This shared node's id.
fn this_node(state_files: &std::path::Path) -> Option<String> {
    load_or_create_node_identity(state_files)
        .ok()
        .map(|identity| identity.node_id)
}

/// Deletes what an aborted offer had kept aside on this node (its staging
/// folder, [`super::offers::discard_staged`]), so an abort leaves nothing
/// behind. An offer another shared node received is left to that node
/// (logged).
pub(crate) async fn discard_received(
    state: &AppState,
    library: &LibraryStore,
    session: &UploadSession,
) {
    // An offer's files are kept aside here even before one is received
    // whole, so its staging is always looked at.
    if discard_received_here(state, library, session).await {
        if let Err(err) = mark_discarded(library, &session.upload_id).await {
            tracing::warn!(upload_id = %session.upload_id, error = %err, "could not mark an aborted upload's files deleted; the next sweep retries");
        }
    }
}

/// Deletes the staging folder of `session` ([`discard_received`]). Answers
/// true once it is gone. Answers false, leaving the upload `discarding`,
/// when another shared node received it (that node's sweep deletes its
/// files) or the folder could not be deleted (the next sweep retries).
async fn discard_received_here(
    state: &AppState,
    library: &LibraryStore,
    session: &UploadSession,
) -> bool {
    let files_dir = state.config.read().await.paths().files_dir.clone();
    if this_node(&files_dir).as_deref() != Some(session.receiving_node_id.as_str()) {
        tracing::warn!(
            upload_id = %session.upload_id,
            job_id = %session.job_id,
            receiving_node_id = %session.receiving_node_id,
            "an aborted upload was received by another shared node; that node's sweep deletes its files"
        );
        return false;
    }
    super::offers::discard_staged(library, &files_dir, &session.upload_id).await
}

/// Aborts `upload_id` and deletes what it had received.
pub(super) async fn abort_and_discard(state: &AppState, library: &LibraryStore, upload_id: &str) {
    match abort_upload(library, upload_id).await {
        Ok(Some(session)) => discard_received(state, library, &session).await,
        Ok(None) => {}
        Err(err) => {
            tracing::warn!(upload_id, error = %err, "could not abort an upload");
        }
    }
}

/// How often each shared node sweeps the uploads it receives (#292).
#[doc(hidden)]
pub const UPLOAD_SWEEP_EVERY: Duration = Duration::from_secs(5 * 60);

/// Starts this node's upload sweep: every [`UPLOAD_SWEEP_EVERY`] it aborts
/// each open upload it receives whose fence is no longer live (the Host
/// vanished mid-title, so no further file, commit, renewal or finish will
/// come) and deletes what each received, and deletes the files of uploads
/// aborted on another node that this node received ([`sweep_uploads_once`]).
#[doc(hidden)]
pub fn spawn_upload_sweep(state: Arc<AppState>) {
    bookclerk_config::task::spawn_service("node_api.upload_sweep", async move {
        let mut tick = tokio::time::interval_at(
            tokio::time::Instant::now() + UPLOAD_SWEEP_EVERY,
            UPLOAD_SWEEP_EVERY,
        );
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            if let Err(err) = sweep_uploads_once(&state)
                .instrument(bookclerk_config::task::pass_span("node_api.upload_sweep"))
                .await
            {
                tracing::warn!(error = %err, "upload sweep failed");
            }
        }
    });
}

/// One pass of the upload sweep ([`spawn_upload_sweep`]).
///
/// # Returns
///
/// How many uploads it settled: aborted, or whose files are all deleted
/// now. One it could not settle is logged and left to the next pass.
///
/// # Errors
///
/// Returns an error when this node's identity or the uploads to sweep
/// cannot be read.
#[doc(hidden)]
pub async fn sweep_uploads_once(state: &AppState) -> anyhow::Result<usize> {
    let library = state.library_snapshot().await;
    let files_dir = state.config.read().await.paths().files_dir.clone();
    let node_id = load_or_create_node_identity(&files_dir)?.node_id;
    let sessions = uploads_to_sweep(&library, &node_id).await?;
    let mut settled = 0;
    for session in sessions {
        if session.state == "open" {
            if super::offers::take_running(&session.upload_id) {
                continue;
            }
            tracing::info!(upload_id = %session.upload_id, job_id = %session.job_id, "an upload's fence is no longer live or its offer was abandoned; aborting it");
            abort_and_discard(state, &library, &session.upload_id).await;
            settled += 1;
        } else if session.received.is_empty() {
            // Nothing of it reached this node whole.
            super::offers::discard_staged(&library, &files_dir, &session.upload_id).await;
            match mark_discarded(&library, &session.upload_id).await {
                Ok(()) => settled += 1,
                Err(err) => {
                    tracing::warn!(upload_id = %session.upload_id, error = %err, "could not mark an aborted upload's files deleted; the next sweep retries");
                }
            }
        } else if discard_received_here(state, &library, &session).await {
            match mark_discarded(&library, &session.upload_id).await {
                Ok(()) => settled += 1,
                Err(err) => {
                    tracing::warn!(upload_id = %session.upload_id, error = %err, "could not mark an aborted upload's files deleted; the next sweep retries");
                }
            }
        }
    }
    settled += super::offers::sweep_orphaned_staging(&library, &files_dir).await;
    Ok(settled)
}

/// Aborts every open upload `node_id` holds under the job's lease
/// generation `generation` (the job finished or its fence was lost) and
/// deletes what each had received.
pub(crate) async fn discard_job_uploads(
    state: &AppState,
    library: &LibraryStore,
    node_id: &str,
    job_id: &str,
    generation: i64,
) {
    match abort_job_uploads(library, node_id, job_id, generation).await {
        Ok(sessions) => {
            for session in &sessions {
                discard_received(state, library, session).await;
            }
        }
        Err(err) => {
            tracing::warn!(job_id, fence = generation, error = %err, "could not abort a job's uploads");
        }
    }
}

/// The upload a request may act on, or the refusal to answer with.
async fn authorized(
    state: &Arc<AppState>,
    library: &LibraryStore,
    parts: &mut axum::http::request::Parts,
    upload_id: &str,
    allow_settled: bool,
) -> Result<UploadSession, Response> {
    check_transport(state, parts, "upload").await?;
    // Upload ids are UUIDs this library made, and name the offer's staging
    // folder: nothing else gets past here.
    let Ok(upload_id) = uuid::Uuid::try_parse(upload_id) else {
        return Err(unauthorized());
    };
    let upload_id = upload_id.hyphenated().to_string();
    let Some(token) = bearer(&parts.headers) else {
        return Err(unauthorized());
    };
    let session = match authorize_upload(library, &upload_id, token, allow_settled).await {
        Ok(Some(session)) => session,
        Ok(None) => return Err(unauthorized()),
        Err(err) => {
            tracing::warn!(%upload_id, error = %err, "upload lookup failed");
            return Err(unavailable());
        }
    };
    let files_dir = state.config.read().await.paths().files_dir.clone();
    if this_node(&files_dir).as_deref() != Some(session.receiving_node_id.as_str()) {
        return Err(answer(StatusCode::MISDIRECTED_REQUEST, "misdirected", None));
    }
    Ok(session)
}

/// Why a streamed file was not written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamFailure {
    /// The job's fence was lost, or the upload was aborted (a newer grant
    /// of the title superseded it).
    Lost,
    /// The body does not match the offer.
    Mismatch,
    /// The connection broke, or the staging folder could not be written.
    Broken,
    /// A file continued from what an earlier write left on disk does not
    /// match the offer. What was on disk may be what is wrong (a crash can
    /// lose the end of it), so the file is asked for once more from byte 0
    /// rather than refused.
    Damaged,
}

/// Re-checks every [`FENCE_CHECK_EVERY`] that the upload's fence is live
/// and the upload still open; sends `true` once either is not, so a stream
/// whose upload a newer grant superseded stops within about a second.
async fn watch_fence(library: LibraryStore, session: UploadSession, lost: watch::Sender<bool>) {
    let mut every = tokio::time::interval(FENCE_CHECK_EVERY);
    every.tick().await;
    loop {
        every.tick().await;
        // A read error proves nothing either way: check again on the next
        // tick. The checks at the end of the stream and the commit gate
        // still refuse a file whose fence cannot be read.
        let open = match load_upload(&library, &session.upload_id).await {
            Ok(Some(current)) => current.state == "open",
            Ok(None) => false,
            Err(_) => continue,
        };
        let live = match upload_fence_live(&library, &session).await {
            Ok(live) => live,
            Err(_) => continue,
        };
        if !open || !live {
            let _ = lost.send(true);
            return;
        }
    }
}

/// Lowercase hex of a digest.
fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Locks by name ([`file_lock_name`], [`copy_lock_name`]), each present
/// while a task holds or waits for it ([`LockEntry`]).
type NamedLocks = std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>;

/// The locks of [`lock_named`].
static NAMED_LOCKS: std::sync::LazyLock<std::sync::Mutex<NamedLocks>> =
    std::sync::LazyLock::new(Default::default);

/// A task's share of one named lock's entry, held while it waits and
/// while it holds the lock. Dropping the last share removes the entry, so
/// the map holds only locks in use (a task cancelled while waiting drops
/// its share too).
struct LockEntry {
    /// The lock's name.
    name: String,
    /// This task's reference to the entry's lock; `None` once dropped.
    lock: Option<Arc<tokio::sync::Mutex<()>>>,
}

impl Drop for LockEntry {
    fn drop(&mut self) {
        let mut locks = NAMED_LOCKS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        drop(self.lock.take());
        // Only the map's own reference is left: no task holds or waits.
        if locks
            .get(&self.name)
            .is_some_and(|lock| Arc::strong_count(lock) == 1)
        {
            locks.remove(&self.name);
        }
    }
}

/// Holds one named lock until dropped.
struct NamedLock {
    /// The held lock; dropped first, so the entry sees it released.
    _guard: tokio::sync::OwnedMutexGuard<()>,
    /// This task's share of the entry, dropped after the guard.
    _entry: LockEntry,
}

/// Waits for, then holds, the in-process lock called `name`. The upload
/// endpoint is this node's only writer and deleter of uploaded files, so
/// a lock here orders its writes and deletes against each other.
async fn lock_named(name: String) -> NamedLock {
    let lock = NAMED_LOCKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(name.clone())
        .or_default()
        .clone();
    let entry = LockEntry {
        name,
        lock: Some(Arc::clone(&lock)),
    };
    let guard = lock.lock_owned().await;
    NamedLock {
        _guard: guard,
        _entry: entry,
    }
}

/// The lock name of declared file `index` of `upload_id` ([`lock_file`]).
/// Neither part holds a newline (an upload id is a UUID).
fn file_lock_name(upload_id: &str, index: usize) -> String {
    format!("file\n{upload_id}\n{index}")
}

/// The lock name of the write of declared file `index` of `upload_id`: held
/// by the write's task while it runs, so a file has one write at a time
/// even when the request that fed it is gone.
fn write_lock_name(upload_id: &str, index: usize) -> String {
    format!("write\n{upload_id}\n{index}")
}

/// Waits until no other PUT of file `index` of `upload_id` runs on this
/// node, then holds that file's lock until the answer is built. Two
/// attempts of one file (a host retrying a stalled PUT) would otherwise
/// stream at once, and the first's failure cleanup ([`discard_copy`])
/// could delete the copy the retry wrote under the same, still owned, key.
async fn lock_file(upload_id: &str, index: usize) -> NamedLock {
    lock_named(file_lock_name(upload_id, index)).await
}

/// `PUT /api/node/v1/uploads/{upload_id}/files/{index}`.
#[utoipa::path(
    put,
    path = "/api/node/v1/uploads/{upload_id}/files/{index}",
    security(("uploadToken" = [])),
    params(
        ("upload_id" = String, Path, description = "Upload id."),
        ("index" = u32, Path, description = "File index in the upload."),
        ("Content-Range" = Option<String>, Header, description = "For a file sent in parts: `bytes <first>-<last>/<size>`, the part this body is, each its own request in order; or `bytes */<size>` with an empty body, which asks for the offset the owner needs next (to resume). A file sent whole carries no range."),
    ),
    request_body(content = crate::openapi::BinaryBody, content_type = "application/octet-stream"),
    responses(
        (status = 200, description = "The file was kept aside for the library's acquire (`received`), or a part that is not the file's last was taken, or a status query was answered, with the offset the owner needs next (`partial`).", body = bookclerk_node_proto::UploadAnswer, examples(
            ("received" = (summary = "The whole file was received.", value = json!({"status": "received"}))),
            ("partial" = (summary = "Send the file from this offset.", value = json!({"status": "partial", "offset": 67_108_864}))),
        )),
        (status = 401, description = "The upload id is unknown, its token is missing, wrong or expired, or the upload is no longer open (committed, aborted or superseded by a newer offer) (`unauthorized`).", body = bookclerk_node_proto::UploadAnswer, example = json!({"status": "unauthorized"})),
        (status = 403, description = "The connection failed the transport policy (`transport_insecure`, with the check in `reason`).", body = crate::http_error::TransportRefused, example = json!({"error": "transport_insecure", "reason": "plain_http"})),
        (status = 404, description = "The node API is not mounted on this listener (`node_api_unmounted`).", body = crate::http_error::ErrorMessage, example = json!({"error": "node_api_unmounted"})),
        (status = 409, description = "The upload lost its fence to a newer one (`lost`).", body = bookclerk_node_proto::UploadAnswer, example = json!({"status": "lost"})),
        (status = 421, description = "This node is not the upload's receiving node (`misdirected`).", body = bookclerk_node_proto::UploadAnswer, example = json!({"status": "misdirected"})),
        (status = 422, description = "The file was refused (`refused`): not in the upload (`unknown_file`), a `Content-Range` that is not exactly a part of the declared file (`invalid_range`), or a size or content mismatch (`size_mismatch`, `content_mismatch`).", body = bookclerk_node_proto::UploadAnswer, examples(
            ("unknown_file" = (summary = "The index names no file of the upload.", value = json!({"status": "refused", "reason": "unknown_file"}))),
            ("invalid_range" = (summary = "The range is not a part of the declared file.", value = json!({"status": "refused", "reason": "invalid_range"}))),
            ("size_mismatch" = (summary = "The body is not the granted size.", value = json!({"status": "refused", "reason": "size_mismatch"}))),
            ("content_mismatch" = (summary = "The body's digest is not the granted one.", value = json!({"status": "refused", "reason": "content_mismatch"}))),
        )),
        (status = 503, description = "Staging or the upload record is unavailable, or the file lock timed out; retry (`unavailable`). With reason `resume`, a part did not start where the file stands, broke part way, or ended a file whose earlier bytes were damaged on disk: send the file from `offset` (0 when nothing of it is kept here).", body = bookclerk_node_proto::UploadAnswer, examples(
            ("unavailable" = (summary = "Retry the request.", value = json!({"status": "unavailable"}))),
            ("resume" = (summary = "Send the file from this offset.", value = json!({"status": "unavailable", "reason": "resume", "offset": 67_108_864}))),
        )),
    ),
)]
pub async fn put_file(
    State(state): State<Arc<AppState>>,
    Path((upload_id, index)): Path<(String, String)>,
    request: Request,
) -> Response {
    let (mut parts, body) = request.into_parts();
    let library = state.library_snapshot().await;
    let session = match authorized(&state, &library, &mut parts, &upload_id, false).await {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let trace = crate::api::single_traceparent(&parts.headers);
    crate::api::in_callers_trace(
        trace,
        put_admitted_file(state, library, session, index, parts, body),
    )
    .await
}

/// The rest of [`put_file`] once the upload's grant admitted the caller:
/// checks the file index and range, then stores the bytes.
///
/// # Arguments
///
/// * `state` - The daemon's shared state.
/// * `library` - The library the upload belongs to.
/// * `session` - The admitted upload.
/// * `index` - The file index as the path names it (unparsed).
/// * `parts` - The request's head.
/// * `body` - The request's body (the file's bytes or one part of them).
///
/// # Returns
///
/// The upload answer [`put_file`] documents.
async fn put_admitted_file(
    state: Arc<AppState>,
    library: LibraryStore,
    session: UploadSession,
    index: String,
    parts: axum::http::request::Parts,
    body: axum::body::Body,
) -> Response {
    // Matched to one of the offer's own files rather than parsed: the index
    // names the file on disk, and nothing of the request reaches a path.
    let Some(index) = (0..session.files.len()).find(|known| known.to_string() == index) else {
        return refused("unknown_file");
    };
    // A retry waits for an attempt still streaming, but not forever: one
    // stalled on a dead connection holds the lock until its body read
    // fails. Past [`FILE_LOCK_WAIT`] the retry answers 503, which the host
    // retries with backoff. The owner cannot tell a slow attempt from a
    // dead one, so a newer attempt never takes the file over: cancelling a
    // live, nearly finished stream for a retry would only cost the host
    // the whole file again.
    let Ok(_file_lock) =
        tokio::time::timeout(FILE_LOCK_WAIT, lock_file(&session.upload_id, index)).await
    else {
        tracing::warn!(upload_id = %session.upload_id, index, "another attempt at an uploaded file is still streaming; asked to retry");
        return unavailable();
    };
    // Another attempt of this file may have finished (or the upload ended)
    // while this one waited: answer from the upload as it stands now.
    let session = match load_upload(&library, &session.upload_id).await {
        Ok(Some(current)) if current.state == "open" => current,
        Ok(_) => return unauthorized(),
        Err(err) => {
            tracing::warn!(upload_id = %session.upload_id, error = %err, "upload lookup failed");
            return unavailable();
        }
    };
    if session.received.contains(&index) {
        return answer(StatusCode::OK, "received", None);
    }
    let size = session.files[index].size;
    let range = match parts.headers.get(header::CONTENT_RANGE) {
        None => None,
        Some(range) => match parse_upload_range(range.as_bytes(), size) {
            Some(range) => Some(range),
            None => return refused("invalid_range"),
        },
    };
    let declared = parts
        .headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    let key = file_lock_name(&session.upload_id, index);
    let part = match range {
        Some(UploadRange::Status) => {
            if declared != Some(0) {
                return refused("size_mismatch");
            }
            // Where the open file stands, or what is kept of a closed one.
            if let Some(stream) = take_part_stream(&key) {
                let next = stream.next;
                put_part_stream(stream);
                return partial(StatusCode::OK, None, next);
            }
            let turn = match closed_file(&state, &library, &session, index).await {
                Ok(turn) => turn,
                Err(answer) => return answer,
            };
            if turn.kept == size {
                return settle_kept(&state, &library, &session, index, key, turn).await;
            }
            return partial(StatusCode::OK, None, turn.kept);
        }
        Some(UploadRange::Part(part)) => Some(part),
        // A file that fits in one request is sent whole, without a range.
        None => None,
    };
    let ranged = part.is_some();
    let part = part.unwrap_or(UploadPart {
        offset: 0,
        length: size,
    });
    if declared != Some(part.length) {
        return refused("size_mismatch");
    }
    let earlier = take_part_stream(&key);
    let stream = match earlier {
        Some(stream) if ranged && stream.next == part.offset => stream,
        Some(stream) if ranged => {
            // Not where the open file stands: say where, and keep it.
            let next = stream.next;
            put_part_stream(stream);
            return partial(StatusCode::SERVICE_UNAVAILABLE, Some("resume"), next);
        }
        earlier => {
            // A whole file starts again: whatever an earlier attempt left
            // open is closed first, and what it left on disk overwritten.
            if let Some(stale) = earlier {
                stale.abandon().await;
            }
            let mut turn = match closed_file(&state, &library, &session, index).await {
                Ok(turn) => turn,
                Err(answer) => return answer,
            };
            if !ranged {
                turn.kept = 0;
            } else if turn.kept == size {
                return settle_kept(&state, &library, &session, index, key, turn).await;
            } else if turn.kept != part.offset {
                // Nothing is open here for this file (an earlier write
                // broke or timed out, or this node restarted): say where
                // what is kept of it ends.
                tracing::info!(upload_id = %session.upload_id, index, offset = part.offset, kept = turn.kept, "an upload part does not continue what is kept of its file; asked to resume");
                return partial(StatusCode::SERVICE_UNAVAILABLE, Some("resume"), turn.kept);
            }
            match start_file(&state, &library, &session, index, key, turn, ranged).await {
                Ok(stream) => stream,
                Err(refusal) => return refusal,
            }
        }
    };
    // Held in a guard while the body is read: a request cancelled part way
    // (its connection dropped before the body ended) keeps what a ranged
    // part handed to the write, exactly as a broken body does.
    let feed = stream.feed.clone();
    let mut feeding = Feeding {
        stream: Some(stream),
        resume_at: ranged.then_some(part.offset),
        handed: 0,
    };
    let fed = feed_part(&feed, body, part.length, &mut feeding.handed).await;
    drop(feed);
    let bytes = feeding.handed;
    let Some(mut stream) = feeding.stream.take() else {
        return unavailable();
    };
    match fed {
        Fed::Part if part.is_last(size) => stream.finish().await,
        Fed::Part => {
            stream.next = part.end();
            put_part_stream(stream);
            partial(StatusCode::OK, None, part.end())
        }
        // A ranged part that broke keeps what reached the write, so the
        // host resends only the rest; a whole file starts again.
        Fed::BodyBroken if ranged => {
            stream.next = part.offset.saturating_add(bytes);
            let next = stream.next;
            put_part_stream(stream);
            partial(StatusCode::SERVICE_UNAVAILABLE, Some("resume"), next)
        }
        Fed::BodyBroken => {
            stream.abandon().await;
            unavailable()
        }
        // The write ended early (a lost fence, a mismatch, a taken key or
        // a failed destination): its answer says why.
        Fed::WriteEnded => stream.finish().await,
    }
}

/// `partial` (200), or `unavailable` with `reason` (503), naming the
/// offset of the next byte of the file the owner needs.
fn partial(code: StatusCode, reason: Option<&str>, next: u64) -> Response {
    let status = if code == StatusCode::OK {
        "partial"
    } else {
        "unavailable"
    };
    (
        code,
        Json(UploadAnswer {
            status: status.into(),
            reason: reason.map(str::to_string),
            offset: Some(next),
        }),
    )
        .into_response()
}

/// A file no write is open for, held so that none opens until this is
/// dropped or handed to [`start_file`].
struct ClosedFile {
    /// The file's write lock ([`write_lock_name`]).
    lock: NamedLock,
    /// Bytes of the file an earlier write left on disk, at most its size.
    kept: u64,
}

/// Waits until no write of file `index` runs here, then answers what an
/// earlier one left of it. The caller holds the file's lock
/// ([`lock_file`]) and found no open [`PartStream`]; a write whose request
/// was cancelled at its last byte can still be ending.
///
/// # Errors
///
/// The answer to send instead: `received` when that write finished the
/// file meanwhile, `unauthorized` when the upload ended, or `unavailable`.
async fn closed_file(
    state: &AppState,
    library: &LibraryStore,
    session: &UploadSession,
    index: usize,
) -> Result<ClosedFile, Response> {
    let name = write_lock_name(&session.upload_id, index);
    let Ok(lock) = tokio::time::timeout(FILE_LOCK_WAIT, lock_named(name)).await else {
        tracing::warn!(upload_id = %session.upload_id, index, "an uploaded file's earlier write is still ending; asked to retry");
        return Err(unavailable());
    };
    match load_upload(library, &session.upload_id).await {
        Ok(Some(current)) if current.state == "open" => {
            if current.received.contains(&index) {
                return Err(answer(StatusCode::OK, "received", None));
            }
        }
        Ok(_) => return Err(unauthorized()),
        Err(err) => {
            tracing::warn!(upload_id = %session.upload_id, error = %err, "upload lookup failed");
            return Err(unavailable());
        }
    }
    let files_dir = state.config.read().await.paths().files_dir.clone();
    let path = super::offers::staged_file(&files_dir, &session.upload_id, index);
    let size = session.files[index].size;
    // A write that ended just before its receipt left the file under its
    // final name; that one is whole, so it comes first.
    let kept = match kept_bytes(&path, size).await {
        Ok(whole) if whole == size => Ok(whole),
        Ok(_) => kept_bytes(&partial_path(&path), size).await,
        Err(err) => Err(err),
    };
    match kept {
        Ok(kept) => Ok(ClosedFile { lock, kept }),
        Err(err) => {
            tracing::warn!(upload_id = %session.upload_id, index, error = %err, "could not read what is kept of an uploaded file");
            Err(unavailable())
        }
    }
}

/// Where the bytes of the staged file `path` go until it is whole.
fn partial_path(path: &std::path::Path) -> std::path::PathBuf {
    path.with_extension("part")
}

/// How many bytes of a file of `size` bytes `path` holds: its length, or 0
/// when it does not exist or is no part of such a file.
///
/// # Errors
///
/// Returns the I/O error when the file cannot be looked at.
async fn kept_bytes(path: &std::path::Path, size: u64) -> io::Result<u64> {
    match tokio::fs::symlink_metadata(path).await {
        Ok(meta) if meta.is_file() && meta.len() <= size => Ok(meta.len()),
        Ok(_) => Ok(0),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(err) => Err(err),
    }
}

/// Ends a file whose every byte is on disk but which was never recorded (a
/// restart came between its last byte and its receipt), and answers as its
/// last part would. It is checked against the offer again, also when it
/// already had its final name.
async fn settle_kept(
    state: &Arc<AppState>,
    library: &LibraryStore,
    session: &UploadSession,
    index: usize,
    key: String,
    turn: ClosedFile,
) -> Response {
    let files_dir = state.config.read().await.paths().files_dir.clone();
    let path = super::offers::staged_file(&files_dir, &session.upload_id, index);
    match tokio::fs::rename(&path, partial_path(&path)).await {
        Ok(()) => {}
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => {
            tracing::warn!(upload_id = %session.upload_id, index, error = %err, "could not take up a kept uploaded file again");
            return unavailable();
        }
    }
    match start_file(state, library, session, index, key, turn, true).await {
        Ok(stream) => stream.finish().await,
        Err(refusal) => refusal,
    }
}

/// How one part's body went into its file's write.
enum Fed {
    /// Every byte of the part was handed to the write.
    Part,
    /// The request body broke, or was not the part's length.
    BodyBroken,
    /// The write stopped reading: it already failed.
    WriteEnded,
}

/// Hands `length` bytes of `body` to a file's write through `feed`, adding
/// each chunk to `handed` once the write has it; answers how it went.
///
/// A body that breaks only after the part's last byte still delivered the
/// whole part, so it counts as [`Fed::Part`]: the write checks the file's
/// size and digest either way.
async fn feed_part(
    feed: &mpsc::Sender<io::Result<Bytes>>,
    body: Body,
    length: u64,
    handed: &mut u64,
) -> Fed {
    let mut stream = body.into_data_stream();
    loop {
        // A write that fails (a lost fence) answers at once, without
        // waiting for a stalled host's next byte.
        let next = tokio::select! {
            next = stream.next() => next,
            () = feed.closed() => return Fed::WriteEnded,
        };
        let Some(Ok(chunk)) = next else {
            break;
        };
        let size = u64::try_from(chunk.len()).unwrap_or(u64::MAX);
        if handed.saturating_add(size) > length {
            return Fed::BodyBroken;
        }
        if feed.send(Ok(chunk)).await.is_err() {
            return Fed::WriteEnded;
        }
        *handed += size;
    }
    if *handed == length {
        Fed::Part
    } else {
        Fed::BodyBroken
    }
}

/// A file's [`PartStream`] while one request's body feeds it.
///
/// Dropped with the stream still inside (the request was cancelled before
/// [`put_file`] took it back), it keeps a ranged part's progress: the
/// stream goes back into [`PART_STREAMS`] at the bytes handed so far, so a
/// status query answers that offset. A whole-file request, or a part that
/// handed its file's last byte, drops the stream instead; that ends the
/// write's input, which completes a whole file and fails a short one.
struct Feeding {
    /// The open file; `None` once [`put_file`] took it back.
    stream: Option<PartStream>,
    /// Offset of the ranged part's first byte; `None` for a whole file.
    resume_at: Option<u64>,
    /// Bytes of the part handed to the write so far.
    handed: u64,
}

impl Drop for Feeding {
    fn drop(&mut self) {
        let (Some(mut stream), Some(offset)) = (self.stream.take(), self.resume_at) else {
            return;
        };
        stream.next = offset.saturating_add(self.handed);
        if stream.next < stream.size {
            tracing::debug!(key = %stream.key, offset = stream.next, "an upload part's request was cancelled; its bytes so far are kept");
            put_part_stream(stream);
        }
    }
}

/// A file whose parts are arriving, between requests: the write that puts
/// every part into the offer's staging folder ([`stage`]) runs in a task of
/// its own, so the parts of one file are one write. Each part's request
/// holds the file's lock ([`lock_file`]) while it feeds the write, so parts
/// never interleave. Dropping it short of the file's end ends the write's
/// stream early: a file sent in parts keeps its bytes on disk, a whole one
/// is deleted. A request cancelled mid-part puts it back ([`Feeding`]).
struct PartStream {
    /// Offset the file's next part must start at.
    next: u64,
    /// The write's input.
    feed: mpsc::Sender<io::Result<Bytes>>,
    /// The write; answers the file's PUT once its stream ends.
    write: tokio::task::JoinHandle<Response>,
    /// Tells this stream's entry in [`PART_STREAMS`] from a newer one of
    /// the same file.
    generation: u64,
    /// The file's [`file_lock_name`], its key in [`PART_STREAMS`].
    key: String,
    /// The file's declared size in bytes.
    size: u64,
}

impl PartStream {
    /// Ends the file's stream after its last part and answers with the
    /// write's outcome.
    async fn finish(self) -> Response {
        drop(self.feed);
        self.write.await.unwrap_or_else(|_| unavailable())
    }

    /// Fails the write and waits for it to end.
    async fn abandon(self) {
        let _ = self
            .feed
            .try_send(Err(io::Error::other("the upload part was abandoned")));
        drop(self.feed);
        let _ = self.write.await;
    }
}

/// Files whose parts are arriving on this node, by [`file_lock_name`]. An
/// entry is out of the map while a part's request feeds it.
static PART_STREAMS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<String, PartStream>>,
> = std::sync::LazyLock::new(Default::default);

/// Hands out [`PartStream::generation`] values.
static PART_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Takes the open file called `key` out of [`PART_STREAMS`].
fn take_part_stream(key: &str) -> Option<PartStream> {
    PART_STREAMS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(key)
}

/// Puts an open file back into [`PART_STREAMS`] to wait for its next part,
/// unless its write already ended (then a later part starts the file
/// again).
fn put_part_stream(stream: PartStream) {
    if stream.write.is_finished() {
        return;
    }
    PART_STREAMS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(stream.key.clone(), stream);
}

/// Removes the entry of `key` once its write ended, unless it is a newer
/// stream of the same file.
fn forget_part_stream(key: &str, generation: u64) {
    let mut streams = PART_STREAMS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if streams
        .get(key)
        .is_some_and(|stream| stream.generation == generation)
    {
        streams.remove(key);
    }
}

/// The write's input: what the parts feed, failing once no part arrives
/// for [`PART_IDLE`].
fn part_body(rx: mpsc::Receiver<io::Result<Bytes>>) -> Body {
    Body::from_stream(futures::stream::unfold(Some(rx), |rx| async move {
        let mut rx = rx?;
        match tokio::time::timeout(PART_IDLE, rx.recv()).await {
            Ok(Some(item)) => Some((item, Some(rx))),
            Ok(None) => None,
            Err(_) => Some((
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "no next upload part arrived",
                )),
                None,
            )),
        }
    }))
}

/// Checks that file `index` of `session` may be written now (the job's
/// fence is live) and starts its write into the offer's staging folder
/// ([`stage`]) in a task of its own, fed through the returned stream.
///
/// # Arguments
///
/// * `state` - The daemon's shared state.
/// * `library` - The library the upload belongs to.
/// * `session` - The upload.
/// * `index` - The file's index in the upload.
/// * `key` - The file's [`file_lock_name`].
/// * `turn` - The file's write lock, and the bytes on disk to continue
///   from (0 starts the file again).
/// * `in_parts` - Whether the file is sent in parts, and so keeps its bytes
///   when its write breaks.
///
/// # Errors
///
/// The answer to send instead: `lost` or `unavailable`.
async fn start_file(
    state: &Arc<AppState>,
    library: &LibraryStore,
    session: &UploadSession,
    index: usize,
    key: String,
    turn: ClosedFile,
    in_parts: bool,
) -> Result<PartStream, Response> {
    match upload_fence_live(library, session).await {
        Ok(true) => {}
        Ok(false) => {
            abort_and_discard(state, library, &session.upload_id).await;
            return Err(lost());
        }
        Err(err) => {
            tracing::warn!(upload_id = %session.upload_id, error = %err, "upload fence check failed");
            return Err(unavailable());
        }
    }
    if turn.kept > 0 {
        tracing::info!(upload_id = %session.upload_id, job_id = %session.job_id, index, kept = turn.kept, "continuing an uploaded file from what is kept of it");
    }
    let next = turn.kept;
    let files_dir = state.config.read().await.paths().files_dir.clone();
    let path = super::offers::staged_file(&files_dir, &session.upload_id, index);
    let (feed, rx) = mpsc::channel(CHANNEL_CHUNKS);
    let generation = PART_GENERATION.fetch_add(1, Ordering::Relaxed);
    let write = {
        let state = Arc::clone(state);
        let library = library.clone();
        let session = session.clone();
        let key = key.clone();
        bookclerk_config::task::spawn(async move {
            let ClosedFile { lock, kept } = turn;
            let from = StageFrom { kept, in_parts };
            let outcome = stage(&library, &session, index, part_body(rx), &path, from).await;
            let response = settle_staged(&state, &library, &session, index, &path, outcome).await;
            forget_part_stream(&key, generation);
            drop(lock);
            response
        })
    };
    Ok(PartStream {
        next,
        feed,
        write,
        generation,
        key,
        size: session.files[index].size,
    })
}

/// Where a file's write starts, and what becomes of it when it breaks.
#[derive(Debug, Clone, Copy)]
struct StageFrom {
    /// Bytes of the file already on disk, which the body continues.
    kept: u64,
    /// The file is sent in parts: a write that breaks leaves its bytes for
    /// the next part instead of deleting them.
    in_parts: bool,
}

/// The SHA-256 of a file that another task is still appending to.
///
/// A file continued from disk needs the digest of bytes this process never
/// saw. Reading them before taking new ones would leave the sending host
/// waiting past its timeout on a large file and a slow disk, so the file is
/// read from its start beside the write, never past what was written.
struct DigestFollower {
    /// How many bytes of the file are written; dropped after the last.
    written: watch::Sender<u64>,
    /// The reading task; answers the digest once `written` is dropped.
    task: tokio::task::JoinHandle<io::Result<Vec<u8>>>,
}

impl DigestFollower {
    /// Starts reading `path`, of which `kept` bytes are written.
    fn start(path: std::path::PathBuf, kept: u64) -> Self {
        let (written, mut limit) = watch::channel(kept);
        let task = bookclerk_config::task::spawn(async move {
            use tokio::io::AsyncReadExt as _;
            let mut file = tokio::fs::File::open(&path).await?;
            let mut hasher = sha2::Sha256::new();
            let mut buf = vec![0u8; DIGEST_CHUNK];
            let mut read = 0u64;
            loop {
                let end = *limit.borrow_and_update();
                while read < end {
                    let want = usize::try_from(end - read)
                        .unwrap_or(DIGEST_CHUNK)
                        .min(DIGEST_CHUNK);
                    let n = file.read(&mut buf[..want]).await?;
                    if n == 0 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    hasher.update(&buf[..n]);
                    read = read.saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
                }
                // An error is the sender dropped with nothing newer sent.
                if limit.changed().await.is_err() {
                    return Ok(hasher.finalize().to_vec());
                }
            }
        });
        Self { written, task }
    }

    /// The digest of the whole file, once it is read to its end.
    async fn finish(self) -> io::Result<Vec<u8>> {
        drop(self.written);
        self.task.await.map_err(io::Error::other)?
    }
}

/// How a file's digest is taken while it is written.
enum RunningDigest {
    /// From its first byte, chunk by chunk.
    Inline(sha2::Sha256),
    /// By reading it back, for a file continued from disk.
    Follower(DigestFollower),
}

impl RunningDigest {
    /// Counts `chunk`, just written, after which the file is `written`
    /// bytes long.
    fn update(&mut self, chunk: &[u8], written: u64) {
        match self {
            Self::Inline(hasher) => hasher.update(chunk),
            Self::Follower(follower) => {
                let _ = follower.written.send(written);
            }
        }
    }

    /// The digest of everything written.
    ///
    /// # Errors
    ///
    /// Returns the I/O error when the file could not be read back.
    async fn finish(self) -> io::Result<Vec<u8>> {
        match self {
            Self::Inline(hasher) => Ok(hasher.finalize().to_vec()),
            Self::Follower(follower) => follower.finish().await,
        }
    }

    /// Drops the digest of a write that failed.
    fn discard(self) {
        if let Self::Follower(follower) = self {
            follower.task.abort();
        }
    }
}

/// Opens `partial` to write a file from byte `kept` on: made anew for 0,
/// else what is there is continued.
///
/// # Errors
///
/// Returns the I/O error when the folder or the file cannot be opened.
async fn open_partial(partial: &std::path::Path, kept: u64) -> io::Result<tokio::fs::File> {
    use tokio::io::AsyncSeekExt as _;
    if let Some(parent) = partial.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    if kept == 0 {
        return tokio::fs::File::create(partial).await;
    }
    let mut out = tokio::fs::OpenOptions::new()
        .write(true)
        .open(partial)
        .await?;
    out.seek(io::SeekFrom::Start(kept)).await?;
    Ok(out)
}

/// Writes `body` to `path` (through a `.part` file beside it, renamed once
/// whole), after the bytes `from` says are already there, checking the
/// whole file's size and digest against the offer and the job's fence. A
/// failed write leaves nothing at either path, except that a file sent in
/// parts whose stream only stopped keeps its `.part` file, for a later part
/// to continue ([`kept_bytes`]).
async fn stage(
    library: &LibraryStore,
    session: &UploadSession,
    index: usize,
    body: Body,
    path: &std::path::Path,
    from: StageFrom,
) -> Result<(), StreamFailure> {
    use tokio::io::AsyncWriteExt as _;
    let file = &session.files[index];
    let partial = partial_path(path);
    let mut out = match open_partial(&partial, from.kept).await {
        Ok(out) => out,
        Err(err) => {
            tracing::warn!(upload_id = %session.upload_id, error = %err, "could not open an offered file's staging");
            return Err(StreamFailure::Broken);
        }
    };
    let (lost_tx, mut lost_rx) = watch::channel(false);
    let watcher =
        bookclerk_config::task::spawn(watch_fence(library.clone(), session.clone(), lost_tx));
    let mut stream = body.into_data_stream();
    let mut digest = if from.kept == 0 {
        RunningDigest::Inline(sha2::Sha256::new())
    } else {
        RunningDigest::Follower(DigestFollower::start(partial.clone(), from.kept))
    };
    let mut seen = from.kept;
    let mut failure = None;
    // The parts stopped coming, with nothing wrong in what arrived.
    let mut stopped = false;
    loop {
        let next = tokio::select! {
            next = stream.next() => next,
            changed = lost_rx.changed() => {
                if changed.is_err() || *lost_rx.borrow() {
                    failure = Some(StreamFailure::Lost);
                    break;
                }
                continue;
            }
        };
        match next {
            None if from.in_parts && seen < file.size => {
                failure = Some(StreamFailure::Broken);
                stopped = true;
                break;
            }
            None => break,
            Some(Err(_)) => {
                failure = Some(StreamFailure::Broken);
                stopped = from.in_parts;
                break;
            }
            Some(Ok(chunk)) => {
                seen = seen.saturating_add(u64::try_from(chunk.len()).unwrap_or(u64::MAX));
                if seen > file.size {
                    failure = Some(StreamFailure::Mismatch);
                    break;
                }
                // Flushed, so the bytes are the file's before they count:
                // a file closed from here on is continued from its length.
                if out.write_all(&chunk).await.is_err() || out.flush().await.is_err() {
                    failure = Some(StreamFailure::Broken);
                    break;
                }
                digest.update(&chunk, seen);
            }
        }
    }
    watcher.abort();
    if (failure.is_none() || stopped) && out.sync_all().await.is_err() {
        failure = Some(StreamFailure::Broken);
        stopped = false;
    }
    drop(out);
    if failure.is_none() {
        failure = match digest.finish().await {
            Err(err) => {
                tracing::warn!(upload_id = %session.upload_id, index, error = %err, "could not read an offered file back for its digest");
                Some(StreamFailure::Broken)
            }
            Ok(found) if seen != file.size || hex_lower(&found) != file.sha256 => {
                Some(if from.kept == 0 {
                    StreamFailure::Mismatch
                } else {
                    StreamFailure::Damaged
                })
            }
            Ok(_) if *lost_rx.borrow() => Some(StreamFailure::Lost),
            Ok(_) => match upload_fence_live(library, session).await {
                Ok(true) => None,
                Ok(false) => Some(StreamFailure::Lost),
                Err(_) => Some(StreamFailure::Broken),
            },
        };
    } else {
        digest.discard();
    }
    if failure.is_none() && tokio::fs::rename(&partial, path).await.is_err() {
        failure = Some(StreamFailure::Broken);
    }
    match failure {
        None => Ok(()),
        Some(failure) => {
            if !stopped {
                let _ = tokio::fs::remove_file(&partial).await;
            }
            Err(failure)
        }
    }
}

/// Records a staged file of an offer, or drops a failed one, and answers
/// its PUT, as [`settle_file`] does for an upload's.
async fn settle_staged(
    state: &AppState,
    library: &LibraryStore,
    session: &UploadSession,
    index: usize,
    path: &std::path::Path,
    outcome: Result<(), StreamFailure>,
) -> Response {
    match outcome {
        Ok(()) => match record_upload_file(library, &session.upload_id, index).await {
            Ok(true) => {
                tracing::info!(upload_id = %session.upload_id, job_id = %session.job_id, index, "a host's offered file is kept aside for the library's acquire");
                answer(StatusCode::OK, "received", None)
            }
            Ok(false) => {
                // No longer open: a committed offer already took its files;
                // an aborted one keeps nothing.
                match load_upload(library, &session.upload_id).await {
                    Ok(Some(current)) if current.state == "committed" => {
                        answer(StatusCode::OK, "received", None)
                    }
                    _ => {
                        let _ = tokio::fs::remove_file(path).await;
                        lost()
                    }
                }
            }
            Err(err) => {
                // The receipt may have been written before the error: the
                // staged file stays, so a receipt never names a missing
                // file. A retried PUT writes it again; the sweep deletes it
                // with the offer otherwise.
                tracing::warn!(upload_id = %session.upload_id, index, error = %err, "could not record an offered file; keeping it for a retry");
                unavailable()
            }
        },
        Err(StreamFailure::Lost) => {
            tracing::warn!(upload_id = %session.upload_id, job_id = %session.job_id, index, "the job's fence was lost mid-offer; aborted");
            abort_and_discard(state, library, &session.upload_id).await;
            lost()
        }
        Err(StreamFailure::Mismatch) => {
            tracing::warn!(upload_id = %session.upload_id, index, "an offered file does not match the offer; dropped");
            refused("content_mismatch")
        }
        Err(StreamFailure::Damaged) => {
            tracing::warn!(upload_id = %session.upload_id, index, "an offered file continued from disk does not match the offer; dropped, and asked for again from its start");
            partial(StatusCode::SERVICE_UNAVAILABLE, Some("resume"), 0)
        }
        Err(StreamFailure::Broken) => unavailable(),
    }
}

/// Closes every file whose parts are arriving, as a restart of this node
/// does: the writes stop where they are and only what is on disk is left.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub async fn close_open_parts_as_a_restart_does() {
    let open: Vec<PartStream> = PART_STREAMS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .drain()
        .map(|(_, stream)| stream)
        .collect();
    for stream in open {
        stream.write.abort();
        let _ = stream.write.await;
    }
}

/// `POST /api/node/v1/uploads/{upload_id}/commit`.
#[utoipa::path(
    post,
    path = "/api/node/v1/uploads/{upload_id}/commit",
    security(("uploadToken" = [])),
    params(("upload_id" = String, Path, description = "Upload id.")),
    request_body = bookclerk_node_proto::UploadCommitRequest,
    responses(
        (status = 200, description = "The commit is recorded (`committed`): the library's own acquire took the offered copy, or found the title's copy already in its destinations and kept that. For a branch's catalog offer of a title this library already holds, the library keeps its own copy. A catalog title is recorded as delivered only while the branch still shares the manifest the offer was granted for; otherwise the branch offers the title again after listing it.", body = bookclerk_node_proto::UploadAnswer, example = json!({"status": "committed"})),
        (status = 202, description = "An offered copy is still being taken through this library's own acquire (`taking`): commit again to wait for it.", body = bookclerk_node_proto::UploadAnswer, example = json!({"status": "taking"})),
        (status = 401, description = "The upload id is unknown, or its token is missing, wrong or expired (`unauthorized`).", body = bookclerk_node_proto::UploadAnswer, example = json!({"status": "unauthorized"})),
        (status = 403, description = "The connection failed the transport policy (`transport_insecure`, with the check in `reason`).", body = crate::http_error::TransportRefused, example = json!({"error": "transport_insecure", "reason": "plain_http"})),
        (status = 404, description = "The node API is not mounted on this listener (`node_api_unmounted`).", body = crate::http_error::ErrorMessage, example = json!({"error": "node_api_unmounted"})),
        (status = 409, description = "The upload lost its fence to a newer one (`lost`).", body = bookclerk_node_proto::UploadAnswer, example = json!({"status": "lost"})),
        (status = 421, description = "This node is not the upload's receiving node (`misdirected`).", body = bookclerk_node_proto::UploadAnswer, example = json!({"status": "misdirected"})),
        (status = 422, description = "The commit was refused (`refused`), with the cause in `reason`: the body does not parse (`invalid_body`); the upload is unknown, aborted (superseded, or already ended by an answered refusal), or its job was cancelled (`unknown_upload`, `upload_aborted`, `job_cancelled`); the upload is not an offer (`not_an_offer`); not every offered file is here: one never arrived, or a restart of the library ended a take that had begun to use them (`files_missing`); the title's holding is gone (`unknown_title`); the library's own acquire could not take the copy, so the title fails on the branch; the acquire may have written part of it before it failed (`copy_not_taken`); the acquire failed after it took the copy, or whether it did is unknown (`take_failed`); no output destination is deployed here any more (`no_destination`); the commit could not be recorded, after the acquire took the copy, kept a copy already in its destinations, or, for a catalog title this library already held, without taking it (`commit_failed`); the title's listing now sells another edition than the one the offer was granted for (`edition_changed`); or an earlier take already acquired the title, so the branch shares its files (`edition_acquired`).", body = bookclerk_node_proto::UploadAnswer, examples(
            ("invalid_body" = (summary = "The body does not parse as a commit request.", value = json!({"status": "refused", "reason": "invalid_body"}))),
            ("unknown_upload" = (summary = "No live upload has this id.", value = json!({"status": "refused", "reason": "unknown_upload"}))),
            ("upload_aborted" = (summary = "The upload was aborted before the commit.", value = json!({"status": "refused", "reason": "upload_aborted"}))),
            ("job_cancelled" = (summary = "The job was cancelled before the commit.", value = json!({"status": "refused", "reason": "job_cancelled"}))),
            ("files_missing" = (summary = "Not every offered file is here.", value = json!({"status": "refused", "reason": "files_missing"}))),
            ("copy_not_taken" = (summary = "The library's acquire could not take the copy.", value = json!({"status": "refused", "reason": "copy_not_taken"}))),
            ("edition_acquired" = (summary = "An earlier take already acquired the title.", value = json!({"status": "refused", "reason": "edition_acquired"}))),
        )),
        (status = 503, description = "Storage or the upload record is unavailable; retry (`unavailable`).", body = bookclerk_node_proto::UploadAnswer, example = json!({"status": "unavailable"})),
    ),
)]
pub async fn post_commit(
    State(state): State<Arc<AppState>>,
    Path(upload_id): Path<String>,
    request: Request,
) -> Response {
    let (mut parts, body) = request.into_parts();
    let library = state.library_snapshot().await;
    let session = match authorized(&state, &library, &mut parts, &upload_id, true).await {
        Ok(session) => session,
        Err(refusal) => return refusal,
    };
    let trace = crate::api::single_traceparent(&parts.headers);
    crate::api::in_callers_trace(trace, async move {
        let Ok(bytes) = axum::body::to_bytes(body, MAX_COMMIT_BODY).await else {
            return refused("invalid_body");
        };
        if serde_json::from_slice::<UploadCommitRequest>(&bytes).is_err() {
            return refused("invalid_body");
        }
        // An offered copy is taken through this node's own acquire, which may
        // outlast one request: the commit starts it and answers `taking` until
        // it ends.
        super::offers::commit(&state, &library, &session).await
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A [`PartStream`] called `key` whose write drains its input until
    /// the input ends, then answers `received`.
    fn draining_stream(key: &str, size: u64) -> PartStream {
        let (feed, mut rx) = mpsc::channel::<io::Result<Bytes>>(CHANNEL_CHUNKS);
        let write = bookclerk_config::task::spawn(async move {
            while rx.recv().await.is_some() {}
            answer(StatusCode::OK, "received", None)
        });
        PartStream {
            next: 0,
            feed,
            write,
            generation: PART_GENERATION.fetch_add(1, Ordering::Relaxed),
            key: key.into(),
            size,
        }
    }

    /// A ranged part's request cancelled part way puts its file back at
    /// the bytes it handed over; a whole-file request, or one that handed
    /// the file's last byte, lets the write end instead.
    #[tokio::test]
    async fn a_cancelled_part_keeps_its_bytes() {
        let key = "feeding-test-ranged";
        drop(Feeding {
            stream: Some(draining_stream(key, 25)),
            resume_at: Some(10),
            handed: 4,
        });
        let kept = take_part_stream(key).map(|stream| stream.next);
        assert_eq!(kept, Some(14));

        let whole = "feeding-test-whole";
        drop(Feeding {
            stream: Some(draining_stream(whole, 25)),
            resume_at: None,
            handed: 4,
        });
        assert!(take_part_stream(whole).is_none());

        let ended = "feeding-test-ended";
        drop(Feeding {
            stream: Some(draining_stream(ended, 25)),
            resume_at: Some(20),
            handed: 5,
        });
        assert!(take_part_stream(ended).is_none());
    }
}
