//! The `file_fingerprint` job: compute the acoustic fingerprint of the
//! audio files on one node's destinations that have none
//! (`docs/adr/audio-fingerprints.md`).
//!
//! A fingerprint needs the whole file decoded, so nothing on the acquire
//! path waits for it. Every other heartbeat (once a minute) a node with
//! `media.fingerprints` on checks whether a destination deployed on it
//! holds a probed audio file with no current print and, when one does,
//! queues a `file_fingerprint` job pinned to this node, below every other
//! job's priority. The job walks those files in `(destination,
//! storage_key)` order. For each it opens the confined media worker's PCM
//! stream over the destination's ranged reads
//! ([`bookclerk_media::MediaPool::open_pcm`]), feeds the samples to
//! [`bookclerk_fingerprint::Recorder`] and stores the print. No audio is
//! parsed in this process: without a worker the walk stops.
//!
//! A node runs few jobs at a time, and a library's first walk may have
//! thousands of books to decode, so one job starts no further file once
//! it has worked for two minutes, and ends when the file it is reading is
//! done; the next beat queues the next slice, after whatever else was
//! waiting. A print is stored only while the file row
//! still carries the `written_at` the walk read, so a file replaced while
//! it was decoded keeps no print of the old bytes. Audio the worker cannot
//! decode is recorded as unreadable and not read again until the file is
//! rewritten; a file that could not be fetched, or whose read stalls or
//! takes more than half an hour, is left for a later walk. A cancelled job
//! stops within seconds, in the middle of a file too.
//! A slice that ends with files left remembers where it stopped, and the
//! next continues from there, so files that keep failing at the front of
//! the order cannot hold the rest back. When a whole pass over the files
//! gets nothing done (no worker, a destination offline), the node waits a
//! day before the next.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use bookclerk_fingerprint::{Recorder, ALGORITHM, MAX_PRINT_HASHES};
use bookclerk_library::{
    EnqueueJobSpec, JobKind, JobPayload, JobTrigger, LibraryStore, NewFilePrint, UnprintedFile,
};
use bookclerk_media::{MediaError, MediaPool};
use chrono::Utc;
use tracing::{debug, warn};

use crate::api::AppState;
use crate::job_handler::JobExecCtx;
use crate::jobs::{admit, job_cancelled, queue_limits, AdmitJob};
use crate::node_api::uploads::{owner_destinations, OwnerDestination};
use crate::samples::StoredFile;

/// How long one job works before it starts no further file. The file it
/// is reading is finished first, within the limits one file is read
/// under, so a file that takes longer than this is not started over on
/// every slice.
const SLICE: Duration = Duration::from_secs(120);

/// How long a node waits after a walk that fingerprinted nothing before it
/// queues another: the cause (no media worker, a destination offline)
/// rarely clears within minutes.
const IDLE_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// Rows read per page of the walk.
const PAGE: u64 = 16;

/// How long a row must stand unchanged before the walk reads its file, as
/// for probes: a row written moments ago may name a file about to be
/// replaced.
const SETTLE: Duration = Duration::from_secs(60 * 60);

/// Decoded chunks that may wait for the recorder before the reader of the
/// worker's stream pauses.
const CHUNK_QUEUE: usize = 4;

/// How long the walk waits for the worker's next decoded chunk before it
/// leaves the file for later: a stalled fetch or worker must not hold the
/// job.
const CHUNK_TIMEOUT: Duration = Duration::from_secs(120);

/// How long one file may take before the walk leaves it for later. Decoding
/// runs hundreds of times faster than the audio plays, so only a very slow
/// destination comes near it.
const FILE_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// How often the walk asks the library, while it reads one file, whether
/// the job was cancelled.
const CANCEL_POLL: Duration = Duration::from_secs(10);

/// The longest single wait for a decoded chunk before the walk looks at
/// the job's cancel flag again.
const CANCEL_STEP: Duration = Duration::from_secs(1);

/// Claim priority of a walk: below the default of 0, so anything else
/// waiting is claimed first.
const PRIORITY: i64 = -10;

/// When this process may queue its next walk after one that got nothing
/// done; `None` when the last walk made progress or none ran.
static IDLE_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);

/// Where this process's pass over the unprinted files stands between
/// slices.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Pass {
    /// The `(destination, storage_key)` of the last file a slice handled;
    /// `None` when the next slice starts a pass from the first file.
    after: Option<(String, String)>,
    /// Whether a slice of this pass stored a print or recorded a file as
    /// unreadable.
    changed: bool,
    /// Whether a slice of this pass left a file for later.
    skipped: bool,
}

/// The pass the next slice continues.
static PASS: Mutex<Pass> = Mutex::new(Pass {
    after: None,
    changed: false,
    skipped: false,
});

/// Takes the pass to continue, leaving a fresh one behind.
fn take_pass() -> Pass {
    std::mem::take(
        &mut *PASS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    )
}

/// Keeps `pass` for the next slice.
fn keep_pass(pass: Pass) {
    *PASS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = pass;
}

/// Sets or clears the wait after an idle walk.
fn set_idle_until(until: Option<Instant>) {
    *IDLE_UNTIL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = until;
}

/// Whether the wait after an idle walk is still running.
fn idle() -> bool {
    IDLE_UNTIL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_some_and(|until| Instant::now() < until)
}

/// The `written_before` cutoff for rows that have stood unchanged for
/// `settle`.
fn settled_before(settle: Duration) -> String {
    chrono::Duration::from_std(settle)
        .map(|d| Utc::now() - d)
        .unwrap_or_else(|_| Utc::now())
        .to_rfc3339()
}

/// The payload of `node_id`'s fingerprint walk.
fn walk_payload(node_id: &str) -> JobPayload {
    JobPayload {
        trigger: JobTrigger::Scheduler,
        node_id: Some(node_id.to_owned()),
        ..JobPayload::default()
    }
}

/// The ids of `destinations`.
fn destination_ids(destinations: &[OwnerDestination]) -> Vec<String> {
    destinations.iter().map(|d| d.id.clone()).collect()
}

/// Admits a `file_fingerprint` job pinned to `node_id`.
///
/// # Returns
///
/// The admission outcome; a walk already queued or running for the node
/// is a [`AdmitJob::Duplicate`].
///
/// # Errors
///
/// Returns the admission error.
pub(crate) async fn enqueue_file_fingerprint(
    state: &AppState,
    node_id: &str,
) -> anyhow::Result<AdmitJob> {
    let (max_pending, max_attempts) = queue_limits(state).await;
    admit(
        state,
        EnqueueJobSpec {
            kind: JobKind::FileFingerprint,
            payload: walk_payload(node_id),
            priority: PRIORITY,
            max_attempts,
            max_pending,
            run_after: None,
        },
    )
    .await
}

/// Queues a fingerprint walk for `node_id` when `media.fingerprints` is on,
/// the last walk did not come up empty within the last day, and a
/// destination deployed here holds a probed audio file with no current
/// print (one that has stood for an hour). The heartbeat calls it once
/// its beat is recorded.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `node_id` - This node.
#[doc(hidden)]
pub async fn queue_file_fingerprint_if_due(state: &AppState, node_id: &str) {
    queue_file_fingerprint_settled(state, node_id, SETTLE).await;
}

/// [`queue_file_fingerprint_if_due`] for rows that have stood for `settle`.
async fn queue_file_fingerprint_settled(state: &AppState, node_id: &str, settle: Duration) {
    if !state.config.read().await.media.fingerprints || idle() {
        return;
    }
    let Ok(destinations) = owner_destinations(state).await else {
        // No destination deployed here: nothing this node could read.
        return;
    };
    let library = state.library_snapshot().await;
    match library
        .unprinted_audio_files(
            &destination_ids(&destinations),
            ALGORITHM,
            &settled_before(settle),
            None,
            1,
        )
        .await
    {
        Ok(rows) if rows.is_empty() => return,
        Ok(_) => {}
        Err(err) => {
            warn!(error = %err, "could not look for audio files without a fingerprint");
            return;
        }
    }
    match enqueue_file_fingerprint(state, node_id).await {
        Ok(AdmitJob::Created(id)) => debug!(job_id = %id, "fingerprint walk queued"),
        Ok(AdmitJob::Duplicate(_)) => {}
        Ok(AdmitJob::QueueFull) => warn!("job queue is full; fingerprint walk not queued"),
        Err(err) => warn!(error = %err, "could not queue the fingerprint walk"),
    }
}

/// What the walk did with one file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Printed {
    /// The print is stored.
    Stored,
    /// The worker could not decode the audio; recorded, not read again
    /// until the file is rewritten.
    Unreadable,
    /// The file could not be fetched or the worker failed; a later walk
    /// tries again.
    Skipped,
    /// The key changed hands, left, or was written again since the page
    /// was read.
    Moved,
    /// There is no confined media worker: no file can be decoded.
    NoWorker,
    /// The job was cancelled while the file was read.
    Cancelled,
}

/// Why a file's audio gave no print.
#[derive(Debug)]
enum Unprinted {
    /// The audio cannot be decoded, or is longer than a print holds.
    Unreadable(String),
    /// A fetch or the worker failed; the file itself may be fine.
    Transient(String),
    /// There is no confined media worker.
    NoWorker,
    /// The job was cancelled while the file was read.
    Cancelled,
}

/// The limits one file is read under.
struct Limits<'a> {
    /// The running job, when there is one to cancel.
    ctx: Option<&'a JobExecCtx>,
    /// Where a cancel request is read from.
    library: &'a LibraryStore,
    /// Longest wait for one decoded chunk.
    chunk: Duration,
    /// Longest time for the whole file.
    file: Duration,
}

impl From<MediaError> for Unprinted {
    fn from(err: MediaError) -> Self {
        match err {
            MediaError::NotIsolated { .. } => Self::NoWorker,
            MediaError::Native(_) | MediaError::Mp4(_) => Self::Unreadable(err.to_string()),
            MediaError::InputMissing(_)
            | MediaError::OutputMissing(_)
            | MediaError::Worker { .. }
            | MediaError::Cover(_)
            | MediaError::Tags(_)
            | MediaError::Archive(_)
            | MediaError::Io(_)
            | MediaError::Other(_) => Self::Transient(err.to_string()),
        }
    }
}

/// A print with the length of the audio it was made from.
struct Recorded {
    /// The hashes.
    print: bookclerk_fingerprint::Print,
    /// Length of the decoded audio, in milliseconds.
    duration_ms: u64,
}

/// Decodes the file at `source` through `pool`'s media worker and
/// fingerprints its audio.
///
/// # Errors
///
/// [`Unprinted`] for audio that cannot be decoded or fetched in the time
/// `limits` allow, for a missing worker and for a cancelled job.
async fn record(
    pool: &MediaPool,
    size: u64,
    source: StoredFile,
    limits: &Limits<'_>,
) -> Result<Recorded, Unprinted> {
    let started = Instant::now();
    let mut polled = started;
    let mut stream = pool.open_pcm(size, 0, source).await?;
    let header = stream.header();
    // The recorder is not `Send` and takes about a millisecond a chunk,
    // so it lives on a blocking thread and is fed through a short queue.
    let (chunks, mut queued) = tokio::sync::mpsc::channel::<Vec<i16>>(CHUNK_QUEUE);
    let recording = bookclerk_config::task::spawn_blocking(move || {
        let mut recorder = Recorder::new(header.sample_rate, header.channels)
            .map_err(|err| Unprinted::Unreadable(err.to_string()))?;
        while let Some(chunk) = queued.blocking_recv() {
            recorder.push(&chunk);
            if recorder.hashes() > MAX_PRINT_HASHES {
                return Err(Unprinted::Unreadable(
                    "the audio is longer than a fingerprint holds".to_owned(),
                ));
            }
        }
        Ok(recorder.finish())
    });
    let mut frames = 0_u64;
    let per_frame = u64::from(header.channels.max(1));
    let mut failed = None;
    let mut waited = Duration::ZERO;
    loop {
        if limits.ctx.is_some_and(JobExecCtx::is_cancelled) {
            failed = Some(Unprinted::Cancelled);
            break;
        }
        if polled.elapsed() >= CANCEL_POLL {
            polled = Instant::now();
            if job_cancelled(limits.ctx, limits.library).await {
                failed = Some(Unprinted::Cancelled);
                break;
            }
        }
        if started.elapsed() >= limits.file {
            failed = Some(Unprinted::Transient(
                "the file took too long to read".to_owned(),
            ));
            break;
        }
        // Checked before the read, not after a wait that ran out: a timer
        // of no length is only polled after the read it bounds, so a chunk
        // already buffered would be taken with no time left to wait for it.
        if waited >= limits.chunk {
            failed = Some(Unprinted::Transient(
                "the media worker sent no audio in time".to_owned(),
            ));
            break;
        }
        // Waits in short steps, so a cancelled job is not held for the
        // whole chunk timeout by a worker that has gone quiet.
        let step = limits.chunk.saturating_sub(waited).min(CANCEL_STEP);
        let chunk = match tokio::time::timeout(step, stream.next_chunk()).await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(_) => {
                waited += step;
                continue;
            }
        };
        waited = Duration::ZERO;
        match chunk {
            Ok(chunk) => {
                frames += u64::try_from(chunk.len()).unwrap_or(u64::MAX) / per_frame;
                if chunks.send(chunk).await.is_err() {
                    // The recorder gave up; its result says why.
                    break;
                }
            }
            Err(err) => {
                failed = Some(Unprinted::from(err));
                break;
            }
        }
    }
    drop(chunks);
    // Ends the worker's stream, so a stalled one does not outlive the file.
    drop(stream);
    let print = recording
        .await
        .map_err(|err| Unprinted::Transient(format!("the recorder stopped: {err}")))?;
    if let Some(failed) = failed {
        return Err(failed);
    }
    let print = print?;
    if print.hashes().is_empty() {
        return Err(Unprinted::Unreadable(
            "the audio is too short to fingerprint".to_owned(),
        ));
    }
    let duration_ms = frames.saturating_mul(1000) / u64::from(header.sample_rate.max(1));
    Ok(Recorded { print, duration_ms })
}

/// Fingerprints one file from `destination` through `pool` and stores what
/// it found.
///
/// # Errors
///
/// Returns the library error of a failed write.
async fn print_one(
    pool: &MediaPool,
    library: &LibraryStore,
    destination: &OwnerDestination,
    file: &UnprintedFile,
    limits: &Limits<'_>,
) -> bookclerk_library::Result<Printed> {
    let key = file.storage_key.as_str();
    let size = match destination.backend.head(key).await {
        Ok(Some(head)) => head.size,
        Ok(None) => return Ok(Printed::Skipped),
        Err(err) => {
            debug!(destination = %destination.id, key, error = %err, "could not stat a file to fingerprint");
            return Ok(Printed::Skipped);
        }
    };
    let source = StoredFile {
        backend: destination.backend.clone_box(),
        key: key.to_owned(),
    };
    let recorded = match record(pool, size, source, limits).await {
        Ok(recorded) => recorded,
        Err(Unprinted::NoWorker) => return Ok(Printed::NoWorker),
        Err(Unprinted::Cancelled) => return Ok(Printed::Cancelled),
        Err(Unprinted::Transient(reason)) => {
            debug!(destination = %destination.id, key, reason, "could not fingerprint a stored file");
            return Ok(Printed::Skipped);
        }
        Err(Unprinted::Unreadable(reason)) => {
            debug!(destination = %destination.id, key, reason, "a stored file's audio cannot be fingerprinted");
            return Ok(
                if library
                    .mark_file_fingerprint_unreadable(file, ALGORITHM)
                    .await?
                {
                    Printed::Unreadable
                } else {
                    Printed::Moved
                },
            );
        }
    };
    let segments = recorded.print.segments();
    let digest = hex::encode(recorded.print.digest());
    let print = NewFilePrint {
        algorithm: ALGORITHM,
        hashes: u64::try_from(recorded.print.hashes().len()).unwrap_or(u64::MAX),
        duration_ms: recorded.duration_ms,
        digest: &digest,
        segments: &segments,
    };
    Ok(if library.store_file_fingerprint(file, &print).await? {
        Printed::Stored
    } else {
        Printed::Moved
    })
}

/// Runs a `file_fingerprint` job on the node it is pinned to.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `ctx` - The claim, for progress and cancellation.
///
/// # Returns
///
/// A one-line summary for the job row.
///
/// # Errors
///
/// Fails when the job is cancelled or the library cannot be read or
/// written; the next walk picks up the files left.
#[doc(hidden)]
pub async fn run_file_fingerprint(
    state: &AppState,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    // The setting may have been turned off while the job waited its turn.
    if !state.config.read().await.media.fingerprints {
        return Ok("fingerprints are turned off".to_owned());
    }
    walk_file_fingerprints(state, ctx, &bookclerk_media::pool(), SETTLE, SLICE).await
}

/// Running totals of one walk.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Totals {
    /// Prints stored.
    stored: u64,
    /// Files recorded as unreadable.
    unreadable: u64,
    /// Files left for a later walk.
    skipped: u64,
    /// Files that changed while they were read.
    moved: u64,
}

impl Totals {
    /// The one-line summary, with how the walk ended.
    fn summary(self, ending: &str) -> String {
        format!(
            "{} file(s) fingerprinted, {} could not be decoded, {} left for later, \
             {} changed hands; {ending}",
            self.stored, self.unreadable, self.skipped, self.moved
        )
    }
}

/// [`run_file_fingerprint`] over rows that have stood for `settle`, decoding
/// through `pool`, starting no further file once `slice` has passed.
async fn walk_file_fingerprints(
    state: &AppState,
    ctx: Option<&JobExecCtx>,
    pool: &MediaPool,
    settle: Duration,
    slice: Duration,
) -> anyhow::Result<String> {
    let started = Instant::now();
    let written_before = settled_before(settle);
    let library = state.library_snapshot().await;
    let destinations = owner_destinations(state).await?;
    let ids = destination_ids(&destinations);
    let limits = Limits {
        ctx,
        library: &library,
        chunk: CHUNK_TIMEOUT,
        file: FILE_TIMEOUT,
    };
    let mut pass = take_pass();
    let mut totals = Totals::default();
    let ending = 'walk: loop {
        if job_cancelled(ctx, &library).await {
            anyhow::bail!("cancelled");
        }
        let page = library
            .unprinted_audio_files(
                &ids,
                ALGORITHM,
                &written_before,
                pass.after.as_ref().map(|(d, k)| (d.as_str(), k.as_str())),
                PAGE,
            )
            .await?;
        if page.is_empty() {
            break "done";
        }
        for file in &page {
            if started.elapsed() >= slice {
                break 'walk "more remain";
            }
            if ctx.is_some_and(JobExecCtx::is_cancelled) {
                anyhow::bail!("cancelled");
            }
            let here = Some((file.destination.clone(), file.storage_key.clone()));
            let Some(destination) = destinations.iter().find(|d| d.id == file.destination) else {
                pass.after = here;
                continue;
            };
            let printed = match print_one(pool, &library, destination, file, &limits).await {
                Ok(printed) => printed,
                Err(error) => {
                    // The next slice starts again at this file.
                    keep_pass(pass);
                    return Err(error.into());
                }
            };
            match printed {
                Printed::Stored => {
                    totals.stored += 1;
                    pass.changed = true;
                }
                Printed::Unreadable => {
                    totals.unreadable += 1;
                    pass.changed = true;
                }
                Printed::Skipped => {
                    totals.skipped += 1;
                    pass.skipped = true;
                }
                Printed::Moved => totals.moved += 1,
                Printed::NoWorker => break 'walk "no confined media worker",
                Printed::Cancelled => {
                    // The next walk starts again at this file.
                    keep_pass(pass);
                    anyhow::bail!("cancelled");
                }
            }
            pass.after = here;
        }
        if let Some(ctx) = ctx {
            let _ = library
                .set_job_progress(&ctx.fence, &totals.summary("working"))
                .await;
        }
    };
    // A slice that ran out of time continues where it stopped on the next
    // beat. A pass that reached the end having changed nothing while files
    // remain, or one with no worker to decode with, would repeat as it is.
    let wait = match ending {
        "more remain" => {
            keep_pass(pass);
            false
        }
        "done" => !pass.changed && pass.skipped,
        _ => {
            keep_pass(pass);
            true
        }
    };
    set_idle_until(wait.then(|| Instant::now() + IDLE_INTERVAL));
    Ok(totals.summary(ending))
}

#[cfg(test)]
#[path = "file_fingerprints_tests.rs"]
mod tests;
