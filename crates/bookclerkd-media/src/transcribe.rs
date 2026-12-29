//! The `transcribe` job: write down what is said in the books on one
//! node's destinations (`docs/adr/transcripts.md`).
//!
//! Transcribing costs far more than anything else done to a stored file,
//! so nothing on the acquire path waits for it and it is the first thing
//! to give way. Every other heartbeat (once a minute) a node whose
//! `media.transcripts` is not `off`, on which a plugin serves the
//! library's speech-to-text model, checks whether a destination deployed
//! on it holds a book with no transcript and, when one does and the node
//! has little else to do, queues a `transcribe` job pinned to this node,
//! below every other job's priority.
//!
//! The job takes one copy of an edition at a time. It plans what to
//! listen to over the copy's whole running time
//! ([`bookclerk_transcript::plan::copy_spans`]): sixteen two-minute
//! windows by default, all of it for an edition someone asked a full
//! transcript of. It opens the confined media worker's PCM stream at each
//! span ([`bookclerk_media::MediaPool::open_pcm`]), brings the audio to
//! 16 kHz mono, cuts it at pauses and runs each stretch through the model
//! with the edition's names as hints. A stretch whose text looks wrong is
//! run again in shorter pieces without hints. No audio is parsed in this
//! process, and the model plugin is handed samples, never a file.
//!
//! Each audio file's text is stored beside it as a transcript file
//! ([`bookclerk_transcript::file`]) and the copy's rows are recorded
//! together, so a transcript a reader finds is whole. A queued walk
//! starts no further book once it has worked for two minutes, and, with
//! `media.transcripts = "idle"`, stops as soon as the node's processors
//! are busy with something else; what it heard so far is kept in a file
//! under the cache folder, and the next slice continues from there. A
//! job an operator started for one edition runs to its end whatever else
//! the node is doing.
//!
//! On a node that serves the library's text-embedding model the job also
//! makes the vectors of what a transcript says
//! (`crate::transcript_vectors`): of each transcript as it is stored,
//! and, as the last part of a walk, of every transcript that has none in
//! that model's space. A node with that model and no speech model does
//! only this.
//!
//! It also counts the words of each transcript into the library's
//! database for the search index (`crate::transcript_words`), as it is
//! stored and, in a walk, of every transcript that has none there. That
//! needs no model, so a node with neither does it for the transcripts it
//! holds.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bookclerk_config::Transcripts;
use bookclerk_discover::Embedder as _;
use bookclerk_integrations::AiRouter;
use bookclerk_library::{
    EnqueueJobSpec, FileOwner, FileRole, JobKind, JobPayload, JobTrigger, LibraryStore,
    NewCopyTranscript, NewFileTranscript, ProbedAudioFile,
};
use bookclerk_media::{MediaError, MediaPool};
use bookclerk_plugin_abi::ai::pack_speech_samples;
use bookclerk_plugin_abi::{
    AiInput, AiRunParams, AiSpeechToTextInput, AiSpeechToTextOutput, AiTask,
};
use bookclerk_storage::ObjectMeta;
use bookclerk_transcript::audio::Resampler;
use bookclerk_transcript::check::{suspicion, Suspicion};
use bookclerk_transcript::cut::{self, Cutter, StretchLimits};
use bookclerk_transcript::file::{self, Transcript, Word};
use bookclerk_transcript::passages::piece_chars;
use bookclerk_transcript::plan::{copy_spans, FileSpan, Mode};
use bookclerk_transcript::{samples_ms, SAMPLES_PER_MS};
use bookclerkd_works::embedding::ModelEmbedder;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use crate::api::AppState;
use crate::job_handler::JobExecCtx;
use crate::jobs::{admit, job_cancelled, queue_limits, AdmitJob};
use crate::node_api::uploads::{owner_destinations, OwnerDestination};
use crate::samples::StoredFile;
use crate::transcript_vectors::{embed_edition, Embedded};
use crate::transcript_words::{count_words, Counted};

/// How long a queued walk works before it starts no further stretch.
const SLICE: Duration = Duration::from_secs(120);

/// How long a node waits after a walk that transcribed nothing before it
/// queues another: the cause (no media worker, a destination offline)
/// rarely clears within minutes.
const IDLE_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// Editions read per page of the walk.
const PAGE: u64 = 16;

/// How long a copy's audio must stand unchanged before the walk reads it:
/// a row written moments ago may name a file about to be replaced.
const SETTLE: Duration = Duration::from_secs(60 * 60);

/// How long the walk waits for the worker's next decoded chunk before it
/// leaves the book for later.
const CHUNK_TIMEOUT: Duration = Duration::from_secs(120);

/// The longest single wait for a decoded chunk before the job looks at
/// its cancel flag again.
const CANCEL_STEP: Duration = Duration::from_secs(1);

/// How often the job asks the library whether it was cancelled.
const CANCEL_POLL: Duration = Duration::from_secs(10);

/// How long the model may take over one stretch.
const RUN_TIMEOUT: Duration = Duration::from_secs(120);

/// Longest a stretch waits for the requests a small server is answering
/// (`bookclerk_config::foreground`); about what the model takes for one.
const STRETCH_WAIT: Duration = Duration::from_secs(5);

/// Claim priority of a walk: below the default of 0, so anything else
/// waiting is claimed first.
const PRIORITY: i64 = -10;

/// The share of the node's processors, in percent, that other work may
/// use before a walk that runs only at idle time gives way.
const BUSY_PERCENT: i64 = 35;

/// How often a walk that runs only at idle time measures what else the
/// node is doing.
const LOAD_EVERY: Duration = Duration::from_secs(20);

/// How long one such measurement watches the processors. Nothing of the
/// walk's own runs meanwhile, so what it sees is other work.
const LOAD_WATCH: Duration = Duration::from_millis(500);

/// What a transcript file's key adds to its audio file's.
pub const TRANSCRIPT_SUFFIX: &str = ".transcript.jsonl";

/// Folder under the cache folder that holds what each unfinished
/// transcript has heard so far.
const CHECKPOINT_DIR: &str = "transcribe";

/// How long an unfinished transcript's file is kept without being
/// touched before a walk removes it.
const CHECKPOINT_KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// When this process may queue its next walk after one that got nothing
/// done; `None` when the last walk made progress or none ran.
static IDLE_UNTIL: Mutex<Option<Instant>> = Mutex::new(None);

/// How often a node removes the words and vectors of transcripts that are
/// gone.
const PRUNE_EVERY: Duration = Duration::from_secs(60 * 60);

/// When this process last removed the words and vectors of transcripts
/// that are gone; `None` before the first time.
static PRUNED_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// Which list of editions a pass is reading.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The editions someone asked a full transcript of.
    #[default]
    Wanted,
    /// The editions with no transcript.
    Unheard,
    /// The editions whose transcript's words are not in the library's
    /// database.
    Words,
    /// The editions whose transcript has no vectors in the space of the
    /// library's text-embedding model.
    Vectors,
}

/// Where this process's pass over the books stands between slices.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Pass {
    /// The list being read.
    stage: Stage,
    /// The last edition of that list a slice finished with; `None` when
    /// the next slice starts the list from its first.
    after: Option<String>,
    /// Whether a slice of this pass stored a transcript or recorded a
    /// copy as unreadable.
    changed: bool,
    /// Whether a slice of this pass left a book for later.
    skipped: bool,
}

/// The pass the next slice continues.
static PASS: Mutex<Pass> = Mutex::new(Pass {
    stage: Stage::Wanted,
    after: None,
    changed: false,
    skipped: false,
});

/// The shortest audio limit of a model the job listens with, in
/// milliseconds. Speech is cut at pauses into stretches of seconds; a
/// model that takes less than one second at a time cannot be given them.
const MIN_MODEL_AUDIO_MS: u32 = 1_000;

/// The editions a job of this process is transcribing, each with the
/// lock its job holds from the first read of the copy to the stored rows.
///
/// Two jobs for one edition (a walk and a job someone asked for) would
/// write the same transcript files beside the audio, one over the other.
static WRITERS: Mutex<BTreeMap<String, Arc<tokio::sync::Mutex<()>>>> = Mutex::new(BTreeMap::new());

/// The lock of `edition_id`, made when no job holds one.
fn writer_lock(edition_id: &str) -> Arc<tokio::sync::Mutex<()>> {
    Arc::clone(
        WRITERS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(edition_id.to_owned())
            .or_default(),
    )
}

/// Forgets the lock of `edition_id` when no job holds or waits for it.
fn drop_writer_lock(edition_id: &str, lock: Arc<tokio::sync::Mutex<()>>) {
    let mut writers = WRITERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // This handle and the map's are the two that remain.
    if Arc::strong_count(&lock) <= 2 {
        writers.remove(edition_id);
    }
}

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

/// Sets or clears the wait after a walk that got nothing done.
fn set_idle_until(until: Option<Instant>) {
    *IDLE_UNTIL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = until;
}

/// Sets or clears when the words and vectors of transcripts that are gone
/// were last removed.
fn set_pruned_at(at: Option<Instant>) {
    *PRUNED_AT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = at;
}

/// Removes the words and vectors of transcripts that are gone. A failure is
/// logged; the next time makes up for it.
async fn prune_orphans(library: &LibraryStore) {
    match library.prune_orphan_transcript_vectors().await {
        Ok(0) => {}
        Ok(removed) => debug!(removed, "removed the vectors of transcripts that are gone"),
        Err(err) => {
            warn!(error = %err, "could not remove the vectors of transcripts that are gone");
        }
    }
    match library.prune_orphan_transcript_words().await {
        Ok(0) => {}
        Ok(editions) => debug!(editions, "removed the words of transcripts that are gone"),
        Err(err) => {
            warn!(error = %err, "could not remove the words of transcripts that are gone");
        }
    }
}

/// [`prune_orphans`], once every [`PRUNE_EVERY`].
///
/// A walk removes them when it ends, but a walk is queued only for work
/// that is due: a book whose audio left takes its transcript rows with
/// it, and in a library with nothing else to hear or embed no walk
/// would come by. So the heartbeat does it too, whatever else is due.
///
/// # Arguments
///
/// * `state` - The daemon.
async fn prune_orphans_if_due(state: &AppState) {
    let due = PRUNED_AT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_none_or(|at| at.elapsed() >= PRUNE_EVERY);
    if !due {
        return;
    }
    // Marked before the delete, so a library that cannot be written is
    // asked again in an hour and not on every beat.
    set_pruned_at(Some(Instant::now()));
    prune_orphans(&state.library_snapshot().await).await;
}

/// Whether the wait after a walk that got nothing done is still running.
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

/// The ids of `destinations`.
fn destination_ids(destinations: &[OwnerDestination]) -> Vec<String> {
    destinations.iter().map(|d| d.id.clone()).collect()
}

/// Whether work that uses `used` of a node's `capacity` (both in
/// millicores) counts as the node being busy. An unknown use does not.
fn is_busy(used: Option<i64>, capacity: i64) -> bool {
    used.is_some_and(|used| {
        used.saturating_mul(100) >= capacity.max(1).saturating_mul(BUSY_PERCENT)
    })
}

/// Says whether the node is busy with other work right now.
type LoadProbe = Arc<dyn Fn() -> bool + Send + Sync>;

/// A [`LoadProbe`] that watches this process's processors, or its
/// cgroup's, for [`LOAD_WATCH`].
fn system_load(files_dir: PathBuf) -> LoadProbe {
    Arc::new(move || {
        let mut sampler = bookclerk_control_plane::NodeSampler::new(&files_dir);
        let _ = sampler.sample();
        std::thread::sleep(LOAD_WATCH);
        let seen = sampler.sample();
        is_busy(seen.cpu_used_millicores, seen.cpu_millicores)
    })
}

/// The payload of a `transcribe` job on `node_id`: the walk, or one
/// edition when `edition_id` names it.
fn job_payload(node_id: &str, edition_id: Option<&str>, trigger: JobTrigger) -> JobPayload {
    JobPayload {
        trigger,
        node_id: Some(node_id.to_owned()),
        title: edition_id.map(str::to_owned),
        ..JobPayload::default()
    }
}

/// Admits a `transcribe` job pinned to `node_id`.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `node_id` - The node whose destinations the job reads.
/// * `edition_id` - The one edition to transcribe; `None` for a walk over
///   every book with no transcript.
/// * `trigger` - Who asked. A job an operator asked for (`api`) does not
///   give way to other work.
///
/// # Returns
///
/// The admission outcome; the same job already queued or running is a
/// [`AdmitJob::Duplicate`].
///
/// # Errors
///
/// Returns the admission error.
pub(crate) async fn enqueue_transcribe(
    state: &AppState,
    node_id: &str,
    edition_id: Option<&str>,
    trigger: JobTrigger,
) -> anyhow::Result<AdmitJob> {
    let (max_pending, max_attempts) = queue_limits(state).await;
    admit(
        state,
        EnqueueJobSpec {
            kind: JobKind::Transcribe,
            payload: job_payload(node_id, edition_id, trigger),
            priority: match trigger {
                JobTrigger::Api => 0,
                JobTrigger::Scheduler => PRIORITY,
            },
            max_attempts,
            max_pending,
            run_after: None,
        },
    )
    .await
}

/// Queues a transcript walk for `node_id` when `media.transcripts` is not
/// `off`, the node is not busy (for `idle`), the last walk did not come
/// up empty within the last day, and a destination deployed here holds
/// something to do: a book to transcribe (whose audio has stood for an
/// hour) where a plugin serves the speech-to-text model, a transcript
/// whose words are not counted, or one without vectors where a plugin
/// serves the text-embedding model. The heartbeat calls it once its
/// beat is recorded.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `node_id` - This node.
/// * `cpu_used_millicores` - What the beat measured in use, when it could.
/// * `cpu_millicores` - The node's processors, in millicores.
#[doc(hidden)]
pub async fn queue_transcribe_if_due(
    state: &AppState,
    node_id: &str,
    cpu_used_millicores: Option<i64>,
    cpu_millicores: i64,
) {
    let busy = is_busy(cpu_used_millicores, cpu_millicores);
    queue_transcribe_settled(state, node_id, busy, SETTLE).await;
}

/// [`queue_transcribe_if_due`] for audio that has stood for `settle`, on
/// a node that is `busy` or not.
async fn queue_transcribe_settled(state: &AppState, node_id: &str, busy: bool, settle: Duration) {
    prune_orphans_if_due(state).await;
    match state.config.read().await.media.transcripts {
        Transcripts::Off => return,
        Transcripts::Idle if busy => return,
        Transcripts::Idle | Transcripts::Always => {}
    }
    if idle() {
        return;
    }
    let router = Arc::clone(&state.deployment_runtime().ai);
    let hears = Speech::current(&router).await.is_some();
    let space = ModelEmbedder::current(&router)
        .await
        .map(|embedder| embedder.space().clone());
    let Ok(destinations) = owner_destinations(state).await else {
        // No destination deployed here: nothing this node could read.
        return;
    };
    let ids = destination_ids(&destinations);
    let library = state.library_snapshot().await;
    let due = async {
        if hears
            && (!library
                .full_transcripts_wanted(&ids, None, 1)
                .await?
                .is_empty()
                || !library
                    .untranscribed_editions(&ids, &settled_before(settle), None, 1)
                    .await?
                    .is_empty())
        {
            return Ok(true);
        }
        if !library
            .transcripts_without_words(&ids, None, 1)
            .await?
            .is_empty()
        {
            return Ok(true);
        }
        Ok::<_, bookclerk_library::LibraryError>(match &space {
            Some(space) => !library
                .transcripts_without_vectors(&ids, space, None, 1)
                .await?
                .is_empty(),
            None => false,
        })
    };
    match due.await {
        Ok(true) => {}
        Ok(false) => return,
        Err(err) => {
            warn!(error = %err, "could not look for books without a transcript");
            return;
        }
    }
    match enqueue_transcribe(state, node_id, None, JobTrigger::Scheduler).await {
        Ok(AdmitJob::Created(id)) => debug!(job_id = %id, "transcript walk queued"),
        Ok(AdmitJob::Duplicate(_)) => {}
        Ok(AdmitJob::QueueFull) => warn!("job queue is full; transcript walk not queued"),
        Err(err) => warn!(error = %err, "could not queue the transcript walk"),
    }
}

/// The library's speech-to-text model on this node.
struct Speech {
    /// The node's model router.
    router: Arc<AiRouter>,
    /// The model's full name, `@<plugin id>/<model id>`.
    name: String,
    /// The revision it listed.
    revision: String,
    /// How long the stretches it is given may be.
    limits: StretchLimits,
    /// Whether it gives a time for every word.
    word_times: bool,
    /// The languages it lists; empty when it lists none.
    languages: Vec<String>,
}

impl Speech {
    /// The model `@library/speech-to-text` names on this node now.
    ///
    /// # Returns
    ///
    /// The model, or `None` when no plugin deployed here serves one, or
    /// the one served states no revision, no audio limit, or a limit
    /// under [`MIN_MODEL_AUDIO_MS`].
    async fn current(router: &Arc<AiRouter>) -> Option<Self> {
        let routed = router.model_for(AiTask::SpeechToText).await?;
        let max_audio_ms = routed
            .model
            .max_audio_ms
            .filter(|ms| *ms >= MIN_MODEL_AUDIO_MS)?;
        let revision = routed.model.revision.clone();
        if revision.is_empty() || !revision.bytes().all(|byte| byte.is_ascii_graphic()) {
            return None;
        }
        Some(Self {
            router: Arc::clone(router),
            name: routed.name(),
            revision,
            limits: StretchLimits::for_model(u64::from(max_audio_ms)),
            word_times: routed.model.word_times,
            languages: routed.model.languages.clone(),
        })
    }

    /// `language` as the model may be told it: only a language it lists.
    fn spoken<'a>(&self, language: Option<&'a str>) -> Option<&'a str> {
        language.filter(|tag| self.languages.iter().any(|listed| listed == tag))
    }

    /// Runs the model on `samples` (16 kHz mono).
    ///
    /// # Errors
    ///
    /// [`Unheard::Transient`] when the model cannot be reached, misses
    /// its deadline, or now answers with another revision.
    async fn run(
        &self,
        samples: &[i16],
        language: Option<&str>,
        hints: &[String],
    ) -> Result<AiSpeechToTextOutput, Unheard> {
        let params = AiRunParams {
            model: self.name.clone(),
            input: AiInput {
                text_embeddings: Default::default(),
                speech_to_text: AiSpeechToTextInput {
                    audio: pack_speech_samples(samples),
                    language: self.spoken(language).map(str::to_owned),
                    hints: hints.to_vec(),
                },
            },
        };
        bookclerk_config::foreground::give_way(STRETCH_WAIT).await;
        let reply = self
            .router
            .run(None, params, RUN_TIMEOUT)
            .await
            .map_err(|err| Unheard::Transient(format!("`{}`: {err}", self.name)))?;
        let output = reply.output.speech_to_text;
        // A model that reloaded since the copy was started writes other
        // text; one transcript is the work of one revision.
        if output.revision != self.revision {
            return Err(Unheard::Transient(format!(
                "`{}` changed while it was transcribing",
                self.name
            )));
        }
        Ok(output)
    }
}

/// Why a copy's audio gave no transcript.
#[derive(Debug)]
enum Unheard {
    /// The audio cannot be decoded.
    Unreadable(String),
    /// A fetch, the worker or the model failed; the copy may be fine.
    Transient(String),
    /// There is no confined media worker.
    NoWorker,
}

impl From<MediaError> for Unheard {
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

/// Why a job stops listening before a copy is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stop {
    /// The job was cancelled.
    Cancelled,
    /// The slice is over.
    SliceOver,
    /// The node is busy with other work.
    Busy,
}

/// When a job stops listening.
pub(crate) struct Pace<'a> {
    /// The running job, when there is one to cancel.
    ctx: Option<&'a JobExecCtx>,
    /// Where a cancel request is read from.
    library: &'a LibraryStore,
    /// When the job started.
    started: Instant,
    /// How long it may work; `None` for as long as it takes.
    slice: Option<Duration>,
    /// What tells it the node is busy; `None` when it does not give way.
    load: Option<LoadProbe>,
    /// When the library was last asked about a cancel.
    polled: Instant,
    /// How often the load is measured.
    load_every: Duration,
    /// When the load was last measured; `None` before the first time.
    measured: Option<Instant>,
}

impl<'a> Pace<'a> {
    /// A pace for a job that started now.
    fn new(ctx: Option<&'a JobExecCtx>, library: &'a LibraryStore, walk: &Walk<'_>) -> Self {
        Self {
            ctx,
            library,
            started: Instant::now(),
            slice: walk.slice,
            load: walk.load.clone(),
            load_every: walk.load_every,
            polled: Instant::now(),
            measured: None,
        }
    }

    /// Whether the job's cancel flag is set, without asking the library.
    fn cancelled(&self) -> bool {
        self.ctx.is_some_and(JobExecCtx::is_cancelled)
    }

    /// Whether someone cancelled the job. Asks the library at most once in
    /// [`CANCEL_POLL`].
    pub(crate) async fn cancel_asked(&mut self) -> bool {
        if self.cancelled() {
            return true;
        }
        if self.polled.elapsed() < CANCEL_POLL {
            return false;
        }
        self.polled = Instant::now();
        job_cancelled(self.ctx, self.library).await
    }

    /// Why the job should stop now, when it should. Measures the load at
    /// most once in `load_every`, the first time at once.
    pub(crate) async fn stop(&mut self) -> Option<Stop> {
        if self.cancel_asked().await {
            return Some(Stop::Cancelled);
        }
        if self
            .slice
            .is_some_and(|slice| self.started.elapsed() >= slice)
        {
            return Some(Stop::SliceOver);
        }
        if let Some(load) = &self.load {
            if self
                .measured
                .is_none_or(|at| at.elapsed() >= self.load_every)
            {
                self.measured = Some(Instant::now());
                let load = Arc::clone(load);
                let busy = bookclerk_config::task::spawn_blocking(move || load())
                    .await
                    .unwrap_or(false);
                if busy {
                    return Some(Stop::Busy);
                }
            }
        }
        None
    }
}

/// `text` as one line of a transcript: its words a space apart, without
/// control characters, cut at a character to the most bytes a stretch's
/// text may have.
fn one_line(text: &str) -> String {
    let limit =
        usize::try_from(bookclerk_plugin_abi::MAX_AI_SPEECH_TEXT_BYTES).unwrap_or(usize::MAX);
    let mut line = String::new();
    for word in text.split_whitespace() {
        let word: String = word.chars().filter(|c| !c.is_control()).collect();
        if word.is_empty() {
            continue;
        }
        if line.len() + word.len() + 1 > limit {
            break;
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(&word);
    }
    line
}

/// What the model wrote for one stretch as a transcript entry.
///
/// # Arguments
///
/// * `output` - The model's reply.
/// * `start_ms` - Where the stretch starts in its file.
/// * `end_ms` - Where it ends; after `start_ms`.
/// * `word_times` - Whether the transcript keeps a time for every word.
///
/// # Returns
///
/// The entry, with every word inside the stretch and in order; `None`
/// when nothing was written.
fn entry(
    output: &AiSpeechToTextOutput,
    start_ms: u64,
    end_ms: u64,
    word_times: bool,
) -> Option<file::Stretch> {
    let text = one_line(&output.text);
    if text.is_empty() || end_ms <= start_ms {
        return None;
    }
    let most_words =
        usize::try_from(bookclerk_plugin_abi::MAX_AI_SPEECH_WORDS).unwrap_or(usize::MAX);
    let most_bytes =
        usize::try_from(bookclerk_plugin_abi::MAX_AI_SPEECH_WORD_BYTES).unwrap_or(usize::MAX);
    let mut words = Vec::new();
    let mut last_start = start_ms;
    for word in output.words.iter().filter(|_| word_times).take(most_words) {
        let written: String = word
            .text
            .chars()
            .filter(|c| !c.is_control() && !c.is_whitespace())
            .collect();
        if written.is_empty() || written.len() > most_bytes {
            continue;
        }
        let starts = start_ms
            .saturating_add(u64::from(word.start_ms))
            .clamp(last_start, end_ms);
        let ends = start_ms
            .saturating_add(u64::from(word.end_ms))
            .clamp(starts, end_ms);
        last_start = starts;
        words.push(Word(written, starts, ends));
    }
    Some(file::Stretch {
        start_ms,
        end_ms,
        text,
        confidence: output
            .confidence
            .and_then(|sure| u8::try_from(sure).ok())
            .filter(|sure| (1..=100).contains(sure)),
        words,
    })
}

/// What a copy's transcript is made with.
struct Hearing<'a> {
    /// Where the audio is decoded.
    pool: &'a MediaPool,
    /// The model.
    speech: &'a Speech,
    /// The edition's names, as hints.
    hints: &'a [String],
    /// The language the edition is read in, when the library knows it.
    language: Option<&'a str>,
}

impl Hearing<'_> {
    /// Transcribes one stretch that starts at `base_ms` plus its own
    /// start in a file, ending no later than `end_ms`.
    ///
    /// A stretch with no speech is not run. One whose text looks wrong is
    /// run again in pieces half as long without hints; a piece that then
    /// repeats itself is left out.
    ///
    /// # Returns
    ///
    /// The entries to add to the file's transcript, in order, and the
    /// language the model said it heard.
    ///
    /// # Errors
    ///
    /// Returns the model's failure.
    async fn stretch(
        &self,
        stretch: &cut::Stretch,
        base_ms: u64,
        end_ms: u64,
    ) -> Result<(Vec<file::Stretch>, Option<String>), Unheard> {
        if stretch.voiced_ms == 0 {
            return Ok((Vec::new(), None));
        }
        let place = |piece: &cut::Stretch, from_ms: u64| {
            let starts = from_ms.saturating_add(piece.start_ms());
            (
                starts.min(end_ms),
                starts.saturating_add(piece.duration_ms()).min(end_ms),
            )
        };
        let whole = self
            .speech
            .run(&stretch.samples, self.language, self.hints)
            .await?;
        let language = whole.language.clone();
        let (starts, ends) = place(stretch, base_ms);
        if suspicion(stretch.voiced_ms, &whole.text, self.hints).is_none() {
            let entries = entry(&whole, starts, ends, self.speech.word_times);
            return Ok((entries.into_iter().collect(), language));
        }
        let mut entries = Vec::new();
        for piece in cut::stretches(&stretch.samples, self.speech.limits.halved()) {
            if piece.voiced_ms == 0 {
                continue;
            }
            let part = self.speech.run(&piece.samples, self.language, &[]).await?;
            match suspicion(piece.voiced_ms, &part.text, &[]) {
                Some(Suspicion::Repeats | Suspicion::EchoesHints) => {}
                Some(Suspicion::LittleText) | None => {
                    let (piece_starts, piece_ends) = place(&piece, starts);
                    entries.extend(entry(
                        &part,
                        piece_starts,
                        piece_ends,
                        self.speech.word_times,
                    ));
                }
            }
        }
        Ok((entries, language))
    }

    /// Listens to `file` of `destination` from `from_ms` to `to_ms` and
    /// adds what was said to `heard`.
    ///
    /// # Returns
    ///
    /// `None` when the span was heard to its end. Otherwise why the job
    /// stopped and where in the file the next slice continues.
    ///
    /// # Errors
    ///
    /// [`Unheard`] for audio that cannot be decoded or fetched, for a
    /// missing worker and for a model that failed.
    async fn span(
        &self,
        destination: &OwnerDestination,
        key: &str,
        (from_ms, to_ms): (u64, u64),
        heard: &mut FileHeard,
        pace: &mut Pace<'_>,
    ) -> Result<Option<(Stop, u64)>, Unheard> {
        if from_ms >= to_ms {
            return Ok(None);
        }
        let size = match destination.backend.head(key).await {
            Ok(Some(head)) => head.size,
            Ok(None) => return Err(Unheard::Transient(format!("{key} is not there"))),
            Err(err) => return Err(Unheard::Transient(err.to_string())),
        };
        let source = StoredFile {
            backend: destination.backend.clone_box(),
            key: key.to_owned(),
        };
        let mut stream = self.pool.open_pcm(size, from_ms, source).await?;
        let header = stream.header();
        let mut resampler = Resampler::new(header.sample_rate, header.channels)
            .map_err(|err| Unheard::Unreadable(err.to_string()))?;
        // The worker starts at a packet, which may sit before or after
        // the place asked for. Audio before it was heard already.
        let base_ms = header.start_ms.max(from_ms);
        let mut skip = base_ms
            .saturating_sub(header.start_ms)
            .saturating_mul(SAMPLES_PER_MS);
        let mut room = to_ms.saturating_sub(base_ms).saturating_mul(SAMPLES_PER_MS);
        let mut cutter = Cutter::new(self.speech.limits);
        let mut samples = Vec::new();
        let mut waited = Duration::ZERO;
        let mut ended = false;
        // Where the next slice continues: after the last stretch heard.
        let mut heard_to_ms = from_ms;
        loop {
            // Hands out what is held before more is read, so a stretch
            // never waits behind the rest of a long span.
            while let Some(stretch) = cutter.next_stretch(ended || room == 0) {
                let (entries, language) = self.stretch(&stretch, base_ms, to_ms).await?;
                heard.add(entries, language);
                let done = stretch
                    .start_sample
                    .saturating_add(u64::try_from(stretch.samples.len()).unwrap_or(u64::MAX));
                heard_to_ms = base_ms.saturating_add(samples_ms(done));
                if let Some(stop) = pace.stop().await {
                    return Ok(Some((stop, heard_to_ms)));
                }
            }
            if ended || room == 0 {
                return Ok(None);
            }
            if pace.cancelled() {
                return Ok(Some((Stop::Cancelled, heard_to_ms)));
            }
            let step = CHUNK_TIMEOUT.saturating_sub(waited).min(CANCEL_STEP);
            let chunk = match tokio::time::timeout(step, stream.next_chunk()).await {
                Ok(Some(chunk)) => chunk?,
                Ok(None) => {
                    samples.clear();
                    resampler.finish(&mut samples);
                    ended = true;
                    Vec::new()
                }
                Err(_) => {
                    waited += step;
                    if waited >= CHUNK_TIMEOUT {
                        return Err(Unheard::Transient(
                            "the media worker sent no audio in time".to_owned(),
                        ));
                    }
                    continue;
                }
            };
            waited = Duration::ZERO;
            if !ended {
                samples.clear();
                resampler.push(&chunk, &mut samples);
            }
            let skipped = usize::try_from(skip)
                .unwrap_or(usize::MAX)
                .min(samples.len());
            skip -= u64::try_from(skipped).unwrap_or(0);
            let kept = samples.get(skipped..).unwrap_or_default();
            let take = usize::try_from(room).unwrap_or(usize::MAX).min(kept.len());
            room -= u64::try_from(take).unwrap_or(0);
            cutter.push(kept.get(..take).unwrap_or_default());
        }
    }
}

/// What has been heard of one file so far.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FileHeard {
    /// The entries, in order.
    stretches: Vec<file::Stretch>,
    /// The language the model first said it heard.
    language: Option<String>,
}

impl FileHeard {
    /// Adds `entries`, each no earlier than the one before it.
    fn add(&mut self, entries: Vec<file::Stretch>, language: Option<String>) {
        for mut entry in entries {
            let after = self.stretches.last().map_or(0, |last| last.end_ms);
            entry.start_ms = entry.start_ms.max(after);
            if entry.end_ms <= entry.start_ms {
                continue;
            }
            for Word(_, starts, ends) in &mut entry.words {
                *starts = (*starts).max(entry.start_ms);
                *ends = (*ends).max(*starts);
            }
            self.stretches.push(entry);
        }
        if self.language.is_none() {
            self.language = language;
        }
    }
}

/// One audio file of the copy a transcript is made of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PlannedFile {
    /// Its storage key.
    key: String,
    /// Its row's `written_at` when the plan was made.
    written_at: String,
    /// Its length, in milliseconds.
    duration_ms: u64,
}

/// What a transcript is being made of and with. Two slices continue one
/// transcript only when all of it is the same.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Plan {
    /// The edition.
    edition_id: String,
    /// The destination the copy is on.
    destination: String,
    /// Sampled or full.
    mode: Mode,
    /// The model's full name.
    model: String,
    /// The model's revision.
    revision: String,
    /// The copy's audio files, in playing order.
    files: Vec<PlannedFile>,
}

/// An unfinished transcript, as it is kept between slices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Checkpoint {
    /// What it is a transcript of.
    plan: Plan,
    /// How many spans of the plan were heard to their end.
    spans_done: usize,
    /// Where in the next span's file to continue, when that span was
    /// started.
    resume_ms: Option<u64>,
    /// What was heard of each file so far.
    heard: Vec<FileHeard>,
}

/// Where the unfinished transcript of `edition_id` is kept under `dir`.
fn checkpoint_path(dir: &Path, edition_id: &str) -> PathBuf {
    let name: String = edition_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    dir.join(format!("{name}.json"))
}

/// The unfinished transcript kept for `plan`, or a fresh one when none
/// is kept or the one kept is of another copy, mode or model.
async fn load_checkpoint(dir: &Path, plan: Plan) -> Checkpoint {
    let kept = tokio::fs::read(checkpoint_path(dir, &plan.edition_id))
        .await
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Checkpoint>(&bytes).ok())
        .filter(|kept| kept.plan == plan && kept.heard.len() == plan.files.len());
    kept.unwrap_or_else(|| Checkpoint {
        heard: vec![FileHeard::default(); plan.files.len()],
        plan,
        spans_done: 0,
        resume_ms: None,
    })
}

/// Keeps `checkpoint` under `dir` for the next slice. A failure only
/// costs the next slice the work of this one.
async fn keep_checkpoint(dir: &Path, checkpoint: &Checkpoint) {
    let path = checkpoint_path(dir, &checkpoint.plan.edition_id);
    let written = async {
        tokio::fs::create_dir_all(dir).await?;
        let bytes = serde_json::to_vec(checkpoint).map_err(std::io::Error::other)?;
        let partial = path.with_extension("json.partial");
        tokio::fs::write(&partial, bytes).await?;
        tokio::fs::rename(&partial, &path).await
    };
    if let Err(err) = written.await {
        warn!(error = %err, "could not keep an unfinished transcript");
    }
}

/// Removes the unfinished transcripts under `dir` that no slice touched
/// for [`CHECKPOINT_KEEP`]: their edition left, or transcripts were
/// turned off.
async fn drop_old_checkpoints(dir: &Path) {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        let old = entry
            .metadata()
            .await
            .ok()
            .and_then(|meta| meta.modified().ok())
            .and_then(|at| at.elapsed().ok())
            .is_some_and(|age| age >= CHECKPOINT_KEEP);
        if old {
            let _ = tokio::fs::remove_file(entry.path()).await;
        }
    }
}

/// What the job did with one edition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Heard {
    /// The transcript is stored.
    Stored,
    /// The worker could not decode the copy; recorded, not read again.
    Unreadable,
    /// The copy could not be fetched, the worker or the model failed, or
    /// no whole copy with known running times is on this node; a later
    /// walk tries again.
    Skipped,
    /// A file of the copy changed hands, left, or was written again
    /// while it was read.
    Moved,
    /// There is no confined media worker: no audio can be decoded.
    NoWorker,
    /// The job stopped before the copy was done; what it heard is kept.
    Paused(Stop),
}

/// What one job works with.
struct Job<'a> {
    /// The library.
    library: &'a LibraryStore,
    /// This node's destinations.
    destinations: &'a [OwnerDestination],
    /// Where the audio is decoded.
    pool: &'a MediaPool,
    /// The model.
    speech: &'a Speech,
    /// Where unfinished transcripts are kept.
    checkpoints: &'a Path,
    /// Whether the job waits for another job of this process that is
    /// transcribing the same edition (a job for one edition does), or
    /// leaves the edition to it (a walk does).
    waits: bool,
}

/// The spans of `file` among `spans` as a transcript header lists them:
/// in order, with spans that touch joined.
fn covered(spans: &[FileSpan], file: usize) -> Vec<(u64, u64)> {
    let mut covered: Vec<(u64, u64)> = Vec::new();
    for span in spans.iter().filter(|span| span.file == file) {
        match covered.last_mut() {
            Some((_, end)) if *end >= span.window.start_ms => {
                *end = (*end).max(span.window.end_ms);
            }
            _ => covered.push((span.window.start_ms, span.window.end_ms)),
        }
    }
    covered
}

impl Job<'_> {
    /// Transcribes one copy of `edition_id` and stores the transcript.
    ///
    /// # Arguments
    ///
    /// * `edition_id` - The edition.
    /// * `mode` - Sampled or full.
    /// * `pace` - When to stop before the copy is done.
    ///
    /// # Errors
    ///
    /// Returns the library error of a failed read or write.
    async fn edition(
        &self,
        edition_id: &str,
        mode: Mode,
        pace: &mut Pace<'_>,
    ) -> bookclerk_library::Result<Heard> {
        let lock = writer_lock(edition_id);
        let heard = {
            let held = if self.waits {
                Some(lock.lock().await)
            } else {
                lock.try_lock().ok()
            };
            match held {
                Some(_held) => self.edition_alone(edition_id, mode, pace).await,
                // Another job is transcribing it.
                None => Ok(Heard::Skipped),
            }
        };
        drop_writer_lock(edition_id, lock);
        heard
    }

    /// [`Self::edition`], for the one job of this process that holds
    /// the edition.
    ///
    /// # Errors
    ///
    /// Returns the library error of a failed read or write.
    async fn edition_alone(
        &self,
        edition_id: &str,
        mode: Mode,
        pace: &mut Pace<'_>,
    ) -> bookclerk_library::Result<Heard> {
        // A full transcript stays when a sample would follow it: a walk
        // that listed the book before a job someone asked for stored the
        // whole text has nothing to add.
        if mode == Mode::Sample {
            let stands = self.library.edition_transcript(edition_id).await?;
            if stands
                .iter()
                .any(|row| row.mode == Mode::Full && row.readable)
            {
                return Ok(Heard::Stored);
            }
        }
        // The stamps are read on both sides of the running times they
        // stand for: a file written again between the two reads would
        // otherwise lend its new stamp to the old running time.
        let stamps_before = self.edition_stamps(edition_id).await?;
        let files = self.library.edition_audio_files(edition_id).await?;
        let Some((destination, copy)) = crate::chapter_align::copy_here(self.destinations, &files)
        else {
            return Ok(Heard::Skipped);
        };
        let stamps = self
            .library
            .edition_audio_stamps(edition_id, &destination.id)
            .await?;
        if stamps_before.get(&destination.id) != Some(&stamps) {
            return Ok(Heard::Moved);
        }
        let planned: Option<Vec<PlannedFile>> = copy
            .iter()
            .map(|file| {
                Some(PlannedFile {
                    key: file.storage_key.clone(),
                    written_at: stamps
                        .iter()
                        .find(|(key, _)| *key == file.storage_key)
                        .map(|(_, written_at)| written_at.clone())?,
                    duration_ms: ProbedAudioFile::duration_ms(file)?,
                })
            })
            .collect();
        let Some(planned) = planned else {
            return Ok(Heard::Moved);
        };
        let plan = Plan {
            edition_id: edition_id.to_owned(),
            destination: destination.id.clone(),
            mode,
            model: self.speech.name.clone(),
            revision: self.speech.revision.clone(),
            files: planned,
        };
        let durations: Vec<u64> = plan.files.iter().map(|file| file.duration_ms).collect();
        let spans = copy_spans(mode, &durations);
        let names = self.library.edition_spoken_names(edition_id).await?;
        let hints = bookclerk_transcript::hints::hints(names.iter().map(String::as_str));
        let language = self
            .library
            .edition_expectation(edition_id)
            .await?
            .and_then(|known| known.language);
        let hearing = Hearing {
            pool: self.pool,
            speech: self.speech,
            hints: &hints,
            language: language.as_deref(),
        };
        let mut checkpoint = load_checkpoint(self.checkpoints, plan).await;
        while let Some(span) = spans.get(checkpoint.spans_done) {
            if let Some(stop) = pace.stop().await {
                keep_checkpoint(self.checkpoints, &checkpoint).await;
                return Ok(Heard::Paused(stop));
            }
            let (Some(file), Some(heard)) = (
                checkpoint.plan.files.get(span.file),
                checkpoint.heard.get_mut(span.file),
            ) else {
                break;
            };
            let from_ms = checkpoint
                .resume_ms
                .map_or(span.window.start_ms, |ms| ms.max(span.window.start_ms));
            let key = file.key.clone();
            let listened = hearing
                .span(
                    destination,
                    &key,
                    (from_ms, span.window.end_ms),
                    heard,
                    pace,
                )
                .await;
            match listened {
                Ok(None) => {
                    checkpoint.spans_done += 1;
                    checkpoint.resume_ms = None;
                }
                Ok(Some((stop, resume_ms))) => {
                    checkpoint.resume_ms = Some(resume_ms);
                    keep_checkpoint(self.checkpoints, &checkpoint).await;
                    return Ok(Heard::Paused(stop));
                }
                Err(Unheard::NoWorker) => return Ok(Heard::NoWorker),
                Err(Unheard::Transient(reason)) => {
                    debug!(
                        edition_id,
                        key, reason, "could not transcribe a stored copy"
                    );
                    keep_checkpoint(self.checkpoints, &checkpoint).await;
                    return Ok(Heard::Skipped);
                }
                Err(Unheard::Unreadable(reason)) => {
                    debug!(
                        edition_id,
                        key, reason, "a stored copy's audio cannot be transcribed"
                    );
                    return self.store(&checkpoint, &spans, false).await;
                }
            }
        }
        self.store(&checkpoint, &spans, true).await
    }

    /// The audio stamps of `edition_id` on each of this node's
    /// destinations, as [`LibraryStore::edition_audio_stamps`] reads them.
    ///
    /// # Errors
    ///
    /// Returns the library error of a failed read.
    async fn edition_stamps(
        &self,
        edition_id: &str,
    ) -> bookclerk_library::Result<BTreeMap<String, Vec<(String, String)>>> {
        let mut stamps = BTreeMap::new();
        for destination in self.destinations {
            stamps.insert(
                destination.id.clone(),
                self.library
                    .edition_audio_stamps(edition_id, &destination.id)
                    .await?,
            );
        }
        Ok(stamps)
    }

    /// Writes the transcript files of a copy that was heard to its end,
    /// or none for an unreadable one, and records the copy's rows.
    ///
    /// A transcript made again writes over the files of the one before,
    /// so the earlier rows are forgotten before the first file is
    /// touched: were the write to stop halfway, they would name a
    /// mixture of old and new text. A later walk then makes the
    /// transcript again.
    ///
    /// # Errors
    ///
    /// Returns the library error of a failed write; when the earlier rows
    /// cannot be forgotten, no transcript file has been written over.
    async fn store(
        &self,
        checkpoint: &Checkpoint,
        spans: &[FileSpan],
        readable: bool,
    ) -> bookclerk_library::Result<Heard> {
        let mut forgotten = false;
        let plan = &checkpoint.plan;
        let Some(destination) = self.destinations.iter().find(|d| d.id == plan.destination) else {
            return Ok(Heard::Skipped);
        };
        let owner = FileOwner::Edition(plan.edition_id.clone());
        let mut rows = Vec::with_capacity(plan.files.len());
        let mut offset_ms = 0_u64;
        for (index, (file, heard)) in plan.files.iter().zip(&checkpoint.heard).enumerate() {
            let covered = covered(spans, index);
            let covered_ms = covered.iter().map(|(start, end)| end - start).sum::<u64>();
            let mut row = NewFileTranscript {
                destination: plan.destination.clone(),
                storage_key: file.key.clone(),
                written_at: file.written_at.clone(),
                transcript_key: String::new(),
                offset_ms,
                duration_ms: file.duration_ms,
                covered_ms: if readable {
                    covered_ms.min(file.duration_ms)
                } else {
                    0
                },
                words: 0,
            };
            offset_ms = offset_ms.saturating_add(file.duration_ms);
            if readable && !heard.stretches.is_empty() {
                let transcript = Transcript {
                    header: file::Header {
                        transcript: file::FORMAT,
                        model: plan.model.clone(),
                        revision: plan.revision.clone(),
                        mode: plan.mode,
                        duration_ms: file.duration_ms,
                        language: heard.language.clone(),
                        word_times: self.speech.word_times,
                        covered,
                    },
                    stretches: heard.stretches.clone(),
                };
                let bytes = match transcript.to_bytes() {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        // What was heard does not make a transcript file;
                        // hearing it again would not either.
                        warn!(edition_id = %plan.edition_id, key = %file.key, error = %err, "a transcript could not be written down");
                        return Ok(Heard::Skipped);
                    }
                };
                let key = format!("{}{TRANSCRIPT_SUFFIX}", file.key);
                if !self
                    .library
                    .record_edition_file(&plan.destination, &key, &owner, FileRole::Transcript)
                    .await?
                {
                    return Ok(Heard::Moved);
                }
                if !forgotten {
                    self.library
                        .forget_copy_transcript(&plan.edition_id)
                        .await?;
                    forgotten = true;
                }
                let meta = ObjectMeta {
                    content_type: Some("application/x-ndjson".to_owned()),
                    content_length: u64::try_from(bytes.len()).ok(),
                    ..ObjectMeta::default()
                };
                if let Err(err) = destination.backend.put(&key, bytes.into(), meta).await {
                    debug!(edition_id = %plan.edition_id, key, error = %err, "could not store a transcript file");
                    return Ok(Heard::Skipped);
                }
                row.words = transcript.word_count();
                row.transcript_key = key;
            }
            rows.push(row);
        }
        let stored = self
            .library
            .store_copy_transcript(&NewCopyTranscript {
                edition_id: &plan.edition_id,
                mode: plan.mode,
                readable,
                model: &plan.model,
                revision: &plan.revision,
                files: &rows,
            })
            .await?;
        let _ = tokio::fs::remove_file(checkpoint_path(self.checkpoints, &plan.edition_id)).await;
        Ok(match (stored, readable) {
            (false, _) => Heard::Moved,
            (true, true) => Heard::Stored,
            (true, false) => Heard::Unreadable,
        })
    }
}

/// Running totals of one job.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Totals {
    /// Transcripts stored.
    stored: u64,
    /// Copies recorded as unreadable.
    unreadable: u64,
    /// Books left for a later walk.
    skipped: u64,
    /// Copies that changed while they were read.
    moved: u64,
    /// Transcripts whose vectors were stored.
    embedded: u64,
    /// Transcripts that stood already whose words were counted.
    counted: u64,
}

impl Totals {
    /// The one-line summary, with how the job ended.
    fn summary(self, ending: &str) -> String {
        let embedded = match self.embedded {
            0 => String::new(),
            embedded => format!(", {embedded} embedded"),
        };
        let counted = match self.counted {
            0 => String::new(),
            counted => format!(", {counted} indexed"),
        };
        format!(
            "{} book(s) transcribed, {} could not be decoded, {} left for later, \
             {} changed{counted}{embedded}; {ending}",
            self.stored, self.unreadable, self.skipped, self.moved
        )
    }
}

/// Runs a `transcribe` job on the node it is pinned to.
///
/// # Arguments
///
/// * `state` - The daemon.
/// * `payload` - The job: its trigger, and the edition when it names one.
/// * `ctx` - The claim, for progress and cancellation.
///
/// # Returns
///
/// A one-line summary for the job row.
///
/// # Errors
///
/// Fails when the job is cancelled, the library cannot be read or
/// written, or an edition an operator named cannot be transcribed here.
#[doc(hidden)]
pub async fn run_transcribe(
    state: &AppState,
    payload: &JobPayload,
    ctx: Option<&JobExecCtx>,
) -> anyhow::Result<String> {
    let (when, files_dir, checkpoints) = {
        let config = state.config.read().await;
        (
            config.media.transcripts,
            config.paths().files_dir.clone(),
            config.paths().cache_dir.join(CHECKPOINT_DIR),
        )
    };
    let asked = payload.trigger == JobTrigger::Api;
    // The setting may have been turned off while the job waited its turn.
    if !asked && when == Transcripts::Off {
        return Ok("transcripts are turned off".to_owned());
    }
    let walk = Walk {
        pool: &bookclerk_media::pool(),
        checkpoints: &checkpoints,
        settle: SETTLE,
        slice: (!asked).then_some(SLICE),
        load: (!asked && when == Transcripts::Idle).then(|| system_load(files_dir)),
        load_every: LOAD_EVERY,
        fresh: asked,
    };
    match payload.title.as_deref() {
        Some(edition_id) => transcribe_edition(state, ctx, &walk, edition_id).await,
        None => walk_transcripts(state, ctx, &walk).await,
    }
}

/// How one job runs.
struct Walk<'a> {
    /// Where the audio is decoded.
    pool: &'a MediaPool,
    /// Where unfinished transcripts are kept.
    checkpoints: &'a Path,
    /// How long a copy's audio must have stood.
    settle: Duration,
    /// How long the job may work; `None` for as long as it takes.
    slice: Option<Duration>,
    /// What tells the job the node is busy; `None` when it does not give
    /// way.
    load: Option<LoadProbe>,
    /// How often the load is measured.
    load_every: Duration,
    /// Whether a walk starts at the first book and leaves the scheduled
    /// walk's place alone: a walk someone asked for covers every book.
    fresh: bool,
}

/// Transcribes the one edition an operator named, in full when someone
/// asked a full transcript of it, sampled otherwise.
///
/// # Errors
///
/// Fails when no model or media worker is here, the edition has no whole
/// copy on this node, the copy changed meanwhile, or the job was
/// cancelled.
async fn transcribe_edition(
    state: &AppState,
    ctx: Option<&JobExecCtx>,
    walk: &Walk<'_>,
    edition_id: &str,
) -> anyhow::Result<String> {
    let library = state.library_snapshot().await;
    let destinations = owner_destinations(state).await?;
    let router = Arc::clone(&state.deployment_runtime().ai);
    let Some(speech) = Speech::current(&router).await else {
        anyhow::bail!("no plugin on this node serves a speech-to-text model");
    };
    let job = Job {
        library: &library,
        destinations: &destinations,
        pool: walk.pool,
        speech: &speech,
        checkpoints: walk.checkpoints,
        waits: true,
    };
    let mut pace = Pace::new(ctx, &library, walk);
    let mut mode = Mode::Sample;
    loop {
        let full = library.full_transcript_requested(edition_id).await?;
        if full {
            mode = Mode::Full;
        }
        match job.edition(edition_id, mode, &mut pace).await? {
            // A full transcript asked for while the sample was heard
            // was folded into this job, so this job hears the rest.
            Heard::Stored => {
                if mode == Mode::Sample && library.full_transcript_requested(edition_id).await? {
                    continue;
                }
                // The transcript stands whatever becomes of its words and
                // vectors: the next walk makes those that are missing.
                match count_words(&library, &destinations, edition_id, &mut pace).await {
                    Ok(Counted::Stored | Counted::Skipped | Counted::Gone) => {}
                    Ok(Counted::Cancelled) => anyhow::bail!("cancelled"),
                    Err(err) => {
                        warn!(edition_id, error = %err, "could not store a transcript's words");
                    }
                }
                if let Some(mut embedder) = ModelEmbedder::current(&router).await {
                    let piece_chars = piece_chars(embedder.max_tokens());
                    let embedded = embed_edition(
                        &library,
                        &destinations,
                        &mut embedder,
                        piece_chars,
                        edition_id,
                        &mut pace,
                    )
                    .await;
                    if let Err(err) = embedded {
                        warn!(edition_id, error = %err, "could not store a transcript's vectors");
                    }
                }
                return Ok(format!("transcribed ({})", mode.as_str()));
            }
            Heard::Unreadable => return Ok("the audio could not be decoded".to_owned()),
            Heard::Skipped => anyhow::bail!(
                "no whole copy of the edition with known running times could be transcribed on this node"
            ),
            Heard::Moved => anyhow::bail!("the copy changed while it was read"),
            Heard::NoWorker => anyhow::bail!("no confined media worker"),
            Heard::Paused(Stop::Cancelled) => anyhow::bail!("cancelled"),
            Heard::Paused(Stop::SliceOver | Stop::Busy) => {
                return Ok("paused; more remains".to_owned())
            }
        }
    }
}

/// One slice of the walk over the books with no transcript: first the
/// editions someone asked a full transcript of, then the rest, sampled,
/// then the transcripts whose words are not counted
/// ([`crate::transcript_words`]) and those with no vectors
/// ([`crate::transcript_vectors`]).
///
/// # Errors
///
/// Fails when the job is cancelled or the library cannot be read or
/// written; the next walk continues with the books left.
async fn walk_transcripts(
    state: &AppState,
    ctx: Option<&JobExecCtx>,
    walk: &Walk<'_>,
) -> anyhow::Result<String> {
    let written_before = settled_before(walk.settle);
    let library = state.library_snapshot().await;
    let destinations = owner_destinations(state).await?;
    let ids = destination_ids(&destinations);
    let router = Arc::clone(&state.deployment_runtime().ai);
    let speech = Speech::current(&router).await;
    let mut embedder = ModelEmbedder::current(&router).await;
    let piece_chars = piece_chars(embedder.as_ref().and_then(ModelEmbedder::max_tokens));
    let no_model = speech.is_none() && embedder.is_none();
    drop_old_checkpoints(walk.checkpoints).await;
    // Without a speech model the walk only counts the words of the
    // transcripts that stand and embeds them.
    let job = speech.as_ref().map(|speech| Job {
        library: &library,
        destinations: &destinations,
        pool: walk.pool,
        speech,
        checkpoints: walk.checkpoints,
        waits: false,
    });
    let mut pace = Pace::new(ctx, &library, walk);
    // A walk someone asked for reads every book from the first; only
    // the scheduled walk continues where its last slice stopped.
    let mut pass = if walk.fresh {
        Pass::default()
    } else {
        take_pass()
    };
    let keep_pass = |pass: Pass| {
        if !walk.fresh {
            keep_pass(pass);
        }
    };
    let mut totals = Totals::default();
    // Whether a book could not be heard for want of a media worker.
    let mut no_worker = false;
    let ending = 'walk: loop {
        if job_cancelled(ctx, &library).await {
            keep_pass(pass);
            anyhow::bail!("cancelled");
        }
        let (page, hearing) = match (pass.stage, &job, &embedder) {
            (Stage::Wanted, Some(job), _) => (
                library
                    .full_transcripts_wanted(&ids, pass.after.as_deref(), PAGE)
                    .await?,
                Some((job, Mode::Full)),
            ),
            (Stage::Unheard, Some(job), _) => (
                library
                    .untranscribed_editions(&ids, &written_before, pass.after.as_deref(), PAGE)
                    .await?,
                Some((job, Mode::Sample)),
            ),
            (Stage::Words, ..) => (
                library
                    .transcripts_without_words(&ids, pass.after.as_deref(), PAGE)
                    .await?,
                None,
            ),
            (Stage::Vectors, _, Some(embedder)) => (
                library
                    .transcripts_without_vectors(
                        &ids,
                        embedder.space(),
                        pass.after.as_deref(),
                        PAGE,
                    )
                    .await?,
                None,
            ),
            (Stage::Wanted | Stage::Unheard, None, _) | (Stage::Vectors, _, None) => {
                (Vec::new(), None)
            }
        };
        if page.is_empty() {
            match pass.stage {
                Stage::Wanted => {
                    pass.stage = Stage::Unheard;
                    pass.after = None;
                    continue;
                }
                Stage::Unheard => {
                    pass.stage = Stage::Words;
                    pass.after = None;
                    continue;
                }
                Stage::Words => {
                    pass.stage = Stage::Vectors;
                    pass.after = None;
                    continue;
                }
                Stage::Vectors => break "done",
            }
        }
        if pass.stage == Stage::Words {
            for edition_id in &page {
                match pace.stop().await {
                    None => {}
                    Some(Stop::Cancelled) => {
                        keep_pass(pass);
                        anyhow::bail!("cancelled");
                    }
                    // The next slice continues at this edition.
                    Some(Stop::SliceOver) => break 'walk "more remain",
                    Some(Stop::Busy) => break 'walk "the node is busy; more remain",
                }
                match count_words(&library, &destinations, edition_id, &mut pace).await {
                    Ok(Counted::Stored) => {
                        totals.counted += 1;
                        pass.changed = true;
                    }
                    Ok(Counted::Skipped) => {
                        totals.skipped += 1;
                        pass.skipped = true;
                    }
                    Ok(Counted::Gone) => {}
                    Ok(Counted::Cancelled) => {
                        keep_pass(pass);
                        anyhow::bail!("cancelled");
                    }
                    Err(error) => {
                        // The next slice starts again at this edition.
                        keep_pass(pass);
                        return Err(error.into());
                    }
                }
                pass.after = Some(edition_id.clone());
            }
            continue;
        }
        let Some((job, mode)) = hearing else {
            let Some(embedder) = embedder.as_mut() else {
                break "done";
            };
            for edition_id in &page {
                let embedded = embed_edition(
                    &library,
                    &destinations,
                    embedder,
                    piece_chars,
                    edition_id,
                    &mut pace,
                )
                .await;
                match embedded {
                    Ok(Embedded::Stored(_)) => {
                        totals.embedded += 1;
                        pass.changed = true;
                    }
                    Ok(Embedded::Skipped) => {
                        totals.skipped += 1;
                        pass.skipped = true;
                    }
                    Ok(Embedded::Gone) => {}
                    Ok(Embedded::Paused(Stop::Cancelled)) => {
                        keep_pass(pass);
                        anyhow::bail!("cancelled");
                    }
                    // The next slice continues this edition.
                    Ok(Embedded::Paused(Stop::SliceOver)) => break 'walk "more remain",
                    Ok(Embedded::Paused(Stop::Busy)) => {
                        break 'walk "the node is busy; more remain"
                    }
                    Err(error) => {
                        // The next slice starts again at this edition.
                        keep_pass(pass);
                        return Err(error.into());
                    }
                }
                pass.after = Some(edition_id.clone());
            }
            continue;
        };
        for edition_id in &page {
            let heard = match job.edition(edition_id, mode, &mut pace).await {
                Ok(heard) => heard,
                Err(error) => {
                    // The next slice starts again at this edition.
                    keep_pass(pass);
                    return Err(error.into());
                }
            };
            match heard {
                Heard::Stored => {
                    totals.stored += 1;
                    pass.changed = true;
                    // The new text is counted and embedded at once; what
                    // fails here the walk's last lists make up for.
                    match count_words(&library, &destinations, edition_id, &mut pace).await {
                        Ok(Counted::Stored | Counted::Skipped | Counted::Gone) => {}
                        Ok(Counted::Cancelled) => {
                            keep_pass(pass);
                            anyhow::bail!("cancelled");
                        }
                        Err(err) => {
                            warn!(edition_id, error = %err, "could not store a transcript's words");
                        }
                    }
                    if let Some(embedder) = embedder.as_mut() {
                        let embedded = embed_edition(
                            &library,
                            &destinations,
                            embedder,
                            piece_chars,
                            edition_id,
                            &mut pace,
                        )
                        .await;
                        pass.after = Some(edition_id.clone());
                        match embedded {
                            Ok(Embedded::Stored(_)) => totals.embedded += 1,
                            Ok(Embedded::Skipped | Embedded::Gone) => {}
                            Ok(Embedded::Paused(Stop::Cancelled)) => {
                                keep_pass(pass);
                                anyhow::bail!("cancelled");
                            }
                            Ok(Embedded::Paused(Stop::SliceOver)) => break 'walk "more remain",
                            Ok(Embedded::Paused(Stop::Busy)) => {
                                break 'walk "the node is busy; more remain"
                            }
                            Err(error) => {
                                keep_pass(pass);
                                return Err(error.into());
                            }
                        }
                    }
                }
                Heard::Unreadable => {
                    totals.unreadable += 1;
                    pass.changed = true;
                }
                Heard::Skipped => {
                    totals.skipped += 1;
                    pass.skipped = true;
                }
                Heard::Moved => totals.moved += 1,
                // Nothing can be heard here. Words and vectors need no
                // audio, so they are still made of the transcripts that
                // stand.
                Heard::NoWorker => {
                    no_worker = true;
                    pass.stage = Stage::Words;
                    pass.after = None;
                    continue 'walk;
                }
                Heard::Paused(Stop::Cancelled) => {
                    keep_pass(pass);
                    anyhow::bail!("cancelled");
                }
                // The next slice continues this edition.
                Heard::Paused(Stop::SliceOver) => break 'walk "more remain",
                Heard::Paused(Stop::Busy) => break 'walk "the node is busy; more remain",
            }
            pass.after = Some(edition_id.clone());
        }
        if let Some(ctx) = ctx {
            let _ = library
                .set_job_progress(&ctx.fence, &totals.summary("working"))
                .await;
        }
    };
    // A slice that stopped early continues where it stopped on the next
    // beat that finds the node free. A pass that reached the end having
    // changed nothing while books remain or without any model, or one with
    // no worker to decode with, would repeat as it is.
    let wait = match ending {
        "done" => {
            // What was made of transcripts that were made again or left.
            prune_orphans(&library).await;
            no_worker || (!pass.changed && (pass.skipped || no_model))
        }
        _ => {
            keep_pass(pass);
            false
        }
    };
    if !walk.fresh {
        set_idle_until(wait.then(|| Instant::now() + IDLE_INTERVAL));
    }
    Ok(totals.summary(match ending {
        "done" if no_worker => "no confined media worker",
        "done" if no_model => "no speech-to-text model",
        ending => ending,
    }))
}

#[cfg(test)]
#[path = "transcribe_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "transcript_vectors_tests.rs"]
mod vector_tests;
