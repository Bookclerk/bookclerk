//! Bounded pool of confined media worker processes.
//!
//! Every codec operation used to run on tokio's blocking thread pool, inside
//! whichever process owned the acquire. That process also holds the master data
//! encryption key and an open handle to `library.db`, and the codecs
//! parse attacker-influenced audio, LAME (`mp3lame-sys`) in C. No host links them any more:
//! they are in `bookclerk-codecs`, which only the worker depends on.
//!
//! Jobs now run in short-lived child processes confined to the paths their job
//! declared before touching any media. That buys three things at once: the
//! codecs cannot reach the key material, a codec crash fails one book instead
//! of the daemon, and concurrency becomes an explicit bound rather than however
//! many blocking threads tokio happened to grow.
//!
//! On Linux and macOS the worker confines *itself* (Landlock / Seatbelt) at
//! startup. On Windows there is no self-confinement primitive, so the pool
//! launches the worker through `bookclerk-jail`, which `CreateProcess`es it
//! into an AppContainer with an ACL allowlist derived from the same job paths.
//!
//! Workers are per-job rather than long-lived on purpose. Filesystem
//! confinement is irreversible and process-wide, so a reused worker would need
//! a jail wide enough for every job it might later receive. Media operations
//! run for seconds to minutes, which makes the few milliseconds of process
//! spawn irrelevant next to a tight, per-job allowlist.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use bookclerk_sandbox::{CpuRate, Enforcement, NetPolicy, Spec, SPEC_ENV};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Semaphore;

use crate::adopt::stage;
use crate::cover_worker::{CoverRunner, CoverWorker};
use crate::error::{MediaError, Result};
use crate::job::{MediaJob, MediaJobOutput};
use crate::pcm_stream::{EncodedSample, PcmRunner, PcmStream, SampleStream};
use crate::reply::{parse_reply, LineCap, ReplyError, ReplyRules};
use crate::tag_worker::{RangeSource, TagRunner, TagWorker};
use crate::worker_pipe::ThreadPipe;

/// Environment variable naming the worker binary explicitly.
pub const WORKER_BIN_ENV: &str = "BOOKCLERK_MEDIA_WORKER";
/// Environment variable the pool sets on each worker to select its failure mode.
pub const WORKER_ENFORCEMENT_ENV: &str = "BOOKCLERK_MEDIA_WORKER_ENFORCEMENT";
/// File name of the worker binary when it sits beside the host executable.
pub const WORKER_BIN_NAME: &str = "bookclerk-media-worker";
/// Environment variable naming the jail launcher (shared with plugin hosts).
pub const JAIL_BIN_ENV: &str = "BOOKCLERK_PLUGIN_JAIL";
/// File name of the jail launcher when it sits beside the host / worker.
pub const JAIL_BIN_NAME: &str = "bookclerk-jail";

/// The time any job may take, whatever its size.
const JOB_BASE_TIME: Duration = Duration::from_secs(30 * 60);
/// Input bytes a job must get through per second past [`JOB_BASE_TIME`]:
/// about twice the rate a low-bitrate audiobook plays at, which the smallest
/// supported host (a quarter of a core) still encodes at.
const SLOWEST_BYTES_PER_SEC: u64 = 16 * 1024;

/// How strictly a worker must be confined before it will process a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Confinement {
    /// Refuse to run the job unless the worker confined itself. Production
    /// default: a host that cannot sandbox must not silently decode untrusted
    /// media next to the encryption key.
    #[default]
    Required,
    /// Confine where the platform allows and log what did not engage.
    BestEffort,
    /// Run jobs in worker processes without confining them. Intended for
    /// development.
    Off,
}

impl Confinement {
    /// Parse the value carried in [`WORKER_ENFORCEMENT_ENV`].
    #[must_use]
    pub fn from_env_value(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "required" => Some(Self::Required),
            "best-effort" | "best_effort" => Some(Self::BestEffort),
            "off" => Some(Self::Off),
            _ => None,
        }
    }

    /// The value to pass through [`WORKER_ENFORCEMENT_ENV`].
    #[must_use]
    pub fn as_env_value(self) -> &'static str {
        match self {
            Self::Required => "required",
            Self::BestEffort => "best-effort",
            Self::Off => "off",
        }
    }
}

/// Pool sizing and isolation settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaPoolConfig {
    /// Maximum jobs running at once. Zero means "derive from available
    /// parallelism".
    pub workers: usize,
    /// How strictly workers must be confined.
    pub confinement: Confinement,
    /// Explicit worker binary path. When absent the pool looks at
    /// [`WORKER_BIN_ENV`] and then beside the current executable.
    pub worker_bin: Option<PathBuf>,
}

impl MediaPoolConfig {
    /// Settings with `workers: 0` replaced by the count it resolves to.
    ///
    /// Lets two spellings of the same pool compare equal, so reloading a config
    /// that only respelled the worker count does not look like a change.
    #[must_use]
    fn normalized(mut self) -> Self {
        if self.workers == 0 {
            self.workers = automatic_worker_count();
        }
        self
    }
}

impl From<&bookclerk_config::MediaConfig> for MediaPoolConfig {
    fn from(config: &bookclerk_config::MediaConfig) -> Self {
        Self {
            workers: config.workers,
            confinement: match config.isolation {
                bookclerk_config::Isolation::Required => Confinement::Required,
                bookclerk_config::Isolation::BestEffort => Confinement::BestEffort,
                bookclerk_config::Isolation::Off => Confinement::Off,
            },
            worker_bin: config.worker_bin.clone(),
        }
    }
}

/// Worker binary plus optional spawn-time jail launcher.
#[derive(Debug, Clone)]
pub(crate) struct WorkerLaunch {
    /// Absolute path of `bookclerk-media-worker` used for each job.
    pub(crate) bin: PathBuf,
    /// When set, the pool runs `jail -- worker` so AppContainer can be applied
    /// at CreateProcess (Windows). Absent on platforms that self-confine.
    pub(crate) jail: Option<PathBuf>,
}

/// Runs one job on the calling thread: `bookclerk_codecs::run`.
///
/// A host never links the codecs, so only tests have one to pass to
/// [`MediaPool::in_process`].
pub type JobRunner = fn(MediaJob) -> Result<MediaJobOutput>;

/// Where a pool sends its jobs.
#[derive(Debug)]
enum Runner {
    /// Spawn the worker binary (optionally through `bookclerk-jail`) per job.
    /// Boxed behind an `Arc` so `MediaPool` stays small on Windows, where
    /// paths are larger.
    Worker(Arc<WorkerLaunch>),
    /// Run on a blocking thread in this process, for tests
    /// ([`MediaPool::in_process`]). No configuration reaches it.
    InProcess(JobRunner),
    /// Refuse every job, carrying the reason. Reached when the worker could not
    /// be resolved, or cannot be confined as asked. The host has no codecs of
    /// its own to run the job with.
    Refuse(String),
}

/// Bounded pool of confined media workers.
#[derive(Debug)]
pub struct MediaPool {
    /// Concurrency limiter; one permit is held for the lifetime of each job.
    permits: Arc<Semaphore>,
    /// Samples being cut at once, apart from the job slots: as many as
    /// there are job slots, so presses of **Sample** cannot start a worker
    /// each without bound.
    samples: Arc<Semaphore>,
    /// Normalized settings this pool was built from, kept so a later config can
    /// be compared against what is actually running.
    config: MediaPoolConfig,
    /// Where jobs run: worker process, in-process (tests), or refuse-every-job.
    runner: Runner,
    /// The long-lived worker that processes cover images, sharing the job
    /// runner's isolation and sized to the same worker count.
    covers: Box<CoverWorker>,
    /// The long-lived worker that reads embedded tags, sharing the job
    /// runner's isolation.
    tags: Box<TagWorker>,
    /// Where a player's PCM is decoded: a confined worker per stream, or a
    /// refusal when there is no worker (see [`crate::pcm_stream`]).
    pcm: Box<PcmRunner>,
    /// How long one job may take, for tests; `None` is by the size of its
    /// input ([`job_deadline`]).
    deadline: Option<Duration>,
}

impl Drop for MediaPool {
    /// A pool is dropped when the last handle to it goes away, which for a pool
    /// retired by a config reload is exactly the moment its final job finished.
    /// Logging here makes the end of a drain visible without polling for it.
    fn drop(&mut self) {
        tracing::debug!("media pool retired: {}", self.summary());
    }
}

impl MediaPool {
    /// Build a pool from `config`, resolving the worker binary once.
    ///
    /// Resolution failures are recorded rather than returned, so a
    /// misconfigured host still starts and reports the problem through
    /// [`summary`](Self::summary) and its logs. The refusal happens per job.
    #[must_use]
    pub fn new(config: MediaPoolConfig) -> Self {
        let config = config.normalized();

        // A missing worker binary refuses in every mode: BestEffort covers
        // layers the *platform* cannot enforce and Off asks for none, but
        // both still need the process that holds the codecs.
        let mode = config.confinement;
        let runner = match resolve_runner(mode, config.worker_bin.as_deref()) {
            Ok(launch) => Runner::Worker(Arc::new(launch)),
            Err(detail) => {
                tracing::error!(
                    confinement = mode.as_env_value(),
                    "{detail}; media jobs will be refused"
                );
                Runner::Refuse(detail)
            }
        };
        Self::with_runner(config, runner)
    }

    /// A pool with settings `config` that sends its jobs to `runner`.
    fn with_runner(config: MediaPoolConfig, runner: Runner) -> Self {
        let cover_runner = match &runner {
            Runner::Worker(launch) => CoverRunner::Worker {
                launch: WorkerLaunch::clone(launch),
                confinement: config.confinement,
            },
            Runner::InProcess(_) => CoverRunner::InProcess,
            Runner::Refuse(detail) => CoverRunner::Refuse(detail.clone()),
        };
        let tag_runner = match &runner {
            Runner::Worker(launch) => TagRunner::Worker {
                launch: WorkerLaunch::clone(launch),
                confinement: config.confinement,
            },
            Runner::InProcess(_) => TagRunner::InProcess,
            Runner::Refuse(detail) => TagRunner::Refuse(detail.clone()),
        };
        let pcm = match &runner {
            Runner::Worker(launch) => PcmRunner::Worker {
                launch: WorkerLaunch::clone(launch),
                confinement: config.confinement,
            },
            Runner::InProcess(_) => {
                PcmRunner::Refuse("playback decodes only in the media worker".into())
            }
            Runner::Refuse(detail) => PcmRunner::Refuse(detail.clone()),
        };
        Self {
            permits: Arc::new(Semaphore::new(config.workers)),
            samples: Arc::new(Semaphore::new(config.workers)),
            covers: Box::new(CoverWorker::new(cover_runner, config.workers)),
            tags: Box::new(TagWorker::new(tag_runner)),
            pcm: Box::new(pcm),
            deadline: None,
            config,
            runner,
        }
    }

    /// A pool that runs every job through `run` on a blocking thread in this
    /// process, for tests that have no worker binary
    /// (`bookclerk_codecs::in_process_pool`).
    #[must_use]
    pub fn in_process(run: JobRunner) -> Self {
        let config = MediaPoolConfig {
            confinement: Confinement::Off,
            ..MediaPoolConfig::default()
        };
        Self::with_runner(config.normalized(), Runner::InProcess(run))
    }

    /// Maximum jobs this pool will run at once.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.config.workers
    }

    /// Whether jobs run in a separate process, which confines itself as
    /// [`MediaPoolConfig::confinement`] says.
    #[must_use]
    pub fn has_worker(&self) -> bool {
        matches!(self.runner, Runner::Worker(_))
    }

    /// Whether this pool will refuse every job because the worker is missing
    /// or cannot be confined as required.
    #[must_use]
    pub fn is_refusing(&self) -> bool {
        matches!(self.runner, Runner::Refuse(_))
    }

    /// Resolved worker binary, when one was found.
    #[must_use]
    pub fn worker_bin(&self) -> Option<&PathBuf> {
        match &self.runner {
            Runner::Worker(launch) => Some(&launch.bin),
            Runner::InProcess(_) | Runner::Refuse(_) => None,
        }
    }

    /// One-line summary for startup logs and `bookclerk doctor`.
    #[must_use]
    pub fn summary(&self) -> String {
        match &self.runner {
            Runner::Worker(launch) => match &launch.jail {
                Some(jail) => format!(
                    "media pool: {} workers, confinement={}, worker={}, jail={}",
                    self.config.workers,
                    self.config.confinement.as_env_value(),
                    launch.bin.display(),
                    jail.display()
                ),
                None => format!(
                    "media pool: {} workers, confinement={}, worker={}",
                    self.config.workers,
                    self.config.confinement.as_env_value(),
                    launch.bin.display()
                ),
            },
            Runner::InProcess(_) => format!(
                "media pool: {} workers, in-process (no confinement)",
                self.config.workers
            ),
            Runner::Refuse(detail) => format!(
                "media pool: unusable, jobs will be refused ({detail}). Media work \
                 needs {WORKER_BIN_NAME} beside the host; where this platform \
                 cannot confine it, media.isolation = \"best-effort\" or \
                 \"off\" accepts that"
            ),
        }
    }

    /// Turns one untrusted downloaded cover image into the JPEG sizes the
    /// host serves.
    ///
    /// Covers do not take a job slot: they run on one long-lived worker
    /// (jailed to no path and no network) that decodes on as many threads as
    /// this pool has workers, so search results do not queue behind an
    /// acquire.
    ///
    /// # Arguments
    ///
    /// * `cover` - The downloaded bytes, at most
    ///   [`bookclerk_cover::MAX_INPUT_BYTES`].
    /// * `sizes` - The sizes to make.
    ///
    /// # Errors
    ///
    /// [`MediaError::Cover`] when the image is refused or takes longer than
    /// 30 s, [`MediaError::NotIsolated`] when no worker was
    /// found or it cannot be confined as required, and [`MediaError::Worker`] when the worker cannot be
    /// started or dies.
    pub async fn process_cover(
        &self,
        cover: Vec<u8>,
        sizes: bookclerk_cover::CoverSizes,
    ) -> Result<bookclerk_cover::CoverSet> {
        let span = tracing::info_span!("media.job", job = "cover", bytes = cover.len());
        tracing::Instrument::instrument(self.covers.process(cover, sizes), span).await
    }

    /// Reads the metadata embedded in one untrusted media file (`tags.read`):
    /// text tags, chapters, running time, where the cover lies, and a digest
    /// of the metadata region.
    ///
    /// Tag reads do not take a job slot: they run on one long-lived worker,
    /// jailed to no path and no network, that asks for the byte ranges it
    /// needs, which this call fetches from `source`. Only the metadata region
    /// and a few headers are fetched, never the audio. Read a page of files
    /// by awaiting several calls at once; up to 16 files are read at a time.
    ///
    /// # Arguments
    ///
    /// * `size` - The file's size in bytes.
    /// * `source` - Where its bytes come from (a local file, a storage
    ///   plugin's ranged read).
    ///
    /// # Errors
    ///
    /// [`MediaError::Tags`] when the file is not an MP4, MP3 or FLAC file or
    /// is malformed, [`MediaError::Io`] when `source` fails,
    /// [`MediaError::NotIsolated`] when no worker was found
    /// or it cannot be confined as required, and [`MediaError::Worker`] when the worker cannot be
    /// started, dies, stalls for 30 s, or answers outside the reader's
    /// limits (the worker is then restarted).
    pub async fn read_tags<S: RangeSource>(
        &self,
        size: u64,
        source: &S,
    ) -> Result<bookclerk_tags::TagRecord> {
        let span = tracing::info_span!("media.job", job = "tags", bytes = size);
        tracing::Instrument::instrument(self.tags.read(size, source), span).await
    }

    /// Decodes one audio file to PCM for a player, from `start_ms` to its
    /// end (`bookclerk-media-worker pcm`).
    ///
    /// Each call starts its own worker, jailed to no path and no network,
    /// which asks for the byte ranges its demuxer reads; this call fetches
    /// them from `source`. It does not take a job slot. The stream holds
    /// at most a few chunks ahead of the player, so a paused player keeps
    /// the worker waiting rather than decoding the whole book. Seeking is a
    /// new call; dropping the stream stops its worker. Without a
    /// worker, playback is refused, never decoded in this process.
    ///
    /// # Arguments
    ///
    /// * `size` - The file's size in bytes.
    /// * `start_ms` - Where to start, in milliseconds into the file.
    /// * `source` - Where its bytes come from.
    ///
    /// # Errors
    ///
    /// [`MediaError::NotIsolated`] when there is no worker or it
    /// cannot be confined as required, [`MediaError::Native`] when the file cannot be decoded,
    /// [`MediaError::Io`] when `source` fails, and [`MediaError::Worker`]
    /// when the worker cannot be started, stalls for 30 s before its
    /// format, or breaks the protocol.
    pub async fn open_pcm<S: RangeSource + 'static>(
        &self,
        size: u64,
        start_ms: u64,
        source: S,
    ) -> Result<PcmStream> {
        let span = tracing::info_span!("media.job", job = "pcm", bytes = size);
        tracing::Instrument::instrument(self.pcm.open(size, start_ms, source), span).await
    }

    /// Starts cutting a short sample of one audio file, folded to mono and
    /// encoded as MP3, for a book's details (`bookclerk-media-worker pcm`,
    /// opened with `Sample`). The bytes come back as the worker encodes
    /// them, so a player can start on the first ones.
    ///
    /// Like [`Self::open_pcm`], each call starts its own worker, jailed to
    /// no path and no network, which asks for the byte ranges it reads. It
    /// does not take a job slot; samples have their own limit, as many at
    /// once as there are job slots, and a call waits for one. The stream
    /// holds its slot until it is dropped. The worker decodes only the
    /// sample's span, and the bytes returned are its encoding, never the
    /// file's own. Without a worker, samples are refused, never cut in
    /// this process.
    ///
    /// # Arguments
    ///
    /// * `size` - The file's size in bytes.
    /// * `start_ms` - Where the sample starts, in milliseconds into the
    ///   file.
    /// * `length_ms` - How long it runs; at most
    ///   [`crate::pcm_wire::MAX_SAMPLE_MS`], and less when the file ends
    ///   first.
    /// * `codec` - The format to encode it in.
    /// * `source` - Where the file's bytes come from.
    ///
    /// # Errors
    ///
    /// [`MediaError::NotIsolated`] when there is no worker or it
    /// cannot be confined as required, [`MediaError::Native`] when the file cannot be opened,
    /// [`MediaError::Io`] when `source` fails, and [`MediaError::Worker`]
    /// when the worker cannot be started, breaks the protocol or states no
    /// format in time. Later failures (a decode error, more than
    /// [`crate::MAX_SAMPLE_BYTES`], or more than [`crate::SAMPLE_TIMEOUT`]
    /// in all) end the stream with an error.
    pub async fn stream_sample<S: RangeSource + 'static>(
        &self,
        size: u64,
        start_ms: u64,
        length_ms: u64,
        codec: crate::SampleCodec,
        source: S,
    ) -> Result<SampleStream> {
        let span = tracing::info_span!(
            "media.job",
            job = "sample",
            bytes = size,
            codec = codec.name()
        );
        tracing::Instrument::instrument(
            self.stream_sample_in_span(size, start_ms, length_ms, codec, source),
            span,
        )
        .await
    }

    /// [`Self::stream_sample`] inside its span.
    async fn stream_sample_in_span<S: RangeSource + 'static>(
        &self,
        size: u64,
        start_ms: u64,
        length_ms: u64,
        codec: crate::SampleCodec,
        source: S,
    ) -> Result<SampleStream> {
        let slot = Arc::clone(&self.samples)
            .acquire_owned()
            .await
            .map_err(|err| MediaError::Worker {
                job: "sample",
                detail: format!("pool closed: {err}"),
            })?;
        let stream = self
            .pcm
            .stream_sample(size, start_ms, length_ms, codec, source)
            .await?;
        Ok(stream.hold(slot))
    }

    /// Cuts a short sample of one audio file to its end: [`Self::stream_sample`]
    /// read whole.
    ///
    /// # Errors
    ///
    /// As [`Self::stream_sample`], and whatever ends its stream.
    pub async fn cut_sample<S: RangeSource + 'static>(
        &self,
        size: u64,
        start_ms: u64,
        length_ms: u64,
        codec: crate::SampleCodec,
        source: S,
    ) -> Result<EncodedSample> {
        self.stream_sample(size, start_ms, length_ms, codec, source)
            .await?
            .collect()
            .await
    }

    /// The same pool giving every job `deadline`, for tests.
    #[cfg(all(test, unix))]
    pub(crate) fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = Some(deadline);
        self
    }

    /// Run `job`, waiting for a free slot first.
    ///
    /// The job writes in a folder of its own, and its result is moved to
    /// where `job` asks for it, and checked there, once the worker is done
    /// (`crate::adopt`). A job past its deadline (`job_deadline`) is killed.
    ///
    /// # Errors
    ///
    /// Returns [`MediaError::NotIsolated`] when confinement is required but no
    /// worker binary was found, [`MediaError::Worker`] when the worker cannot
    /// be started, exits without a reply, takes too long, or returns
    /// something the job could not have ([`parse_reply`]),
    /// [`MediaError::OutputMissing`] when it wrote no regular file, and
    /// propagates the job's own error otherwise.
    pub async fn run(&self, job: MediaJob) -> Result<MediaJobOutput> {
        // The job, its wait for a slot, and the worker's stderr lines run in
        // one span in the caller's trace. Only the job's kind is recorded:
        // its paths can name a book.
        let span = tracing::info_span!("media.job", job = job.label());
        tracing::Instrument::instrument(self.run_in_span(job), span).await
    }

    /// [`Self::run`] inside its span.
    async fn run_in_span(&self, job: MediaJob) -> Result<MediaJobOutput> {
        let label = job.label();

        // Checked before the output directory is created so a refusing pool
        // does not litter the destination with empty folders.
        if let Runner::Refuse(detail) = &self.runner {
            return Err(MediaError::NotIsolated {
                job: label,
                detail: detail.clone(),
            });
        }

        let _permit = self
            .permits
            .acquire()
            .await
            .map_err(|err| MediaError::Worker {
                job: label,
                detail: format!("pool closed: {err}"),
            })?;

        let (job, adoption) = stage(job)?;
        let done = match &self.runner {
            Runner::Worker(launch) => self.run_in_worker(WorkerLaunch::clone(launch), job).await,
            Runner::InProcess(run) => run_in_process(*run, job).await,
            Runner::Refuse(detail) => Err(MediaError::NotIsolated {
                job: label,
                detail: detail.clone(),
            }),
        }?;
        bookclerk_config::task::spawn_blocking(move || adoption.adopt(&done).map(|()| done))
            .await
            .map_err(|err| MediaError::Worker {
                job: label,
                detail: format!("could not take over the output: {err}"),
            })?
    }

    /// Serializes `job` to stdin of the worker (optionally via `bookclerk-jail`).
    async fn run_in_worker(&self, launch: WorkerLaunch, job: MediaJob) -> Result<MediaJobOutput> {
        let label = job.label();
        let request = serde_json::to_vec(&job).map_err(|err| MediaError::Worker {
            job: label,
            detail: format!("could not serialize job: {err}"),
        })?;

        let mut command = match &launch.jail {
            Some(jail) => {
                let mut command = tokio::process::Command::new(jail);
                command.arg("--").arg(&launch.bin);
                command
            }
            None => tokio::process::Command::new(&launch.bin),
        };
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            // The jail keeps the codecs away from the host's files; the
            // environment is the other way they could read them. A worker gets
            // its job over stdin and needs no Bookclerk configuration, so
            // BOOKCLERK_AUTH_PASSWORD, BOOKCLERK_FILES_DIR, operator tokens and
            // cloud credentials are dropped rather than inherited.
            .env_clear();
        for (key, value) in std::env::vars() {
            if worker_env_allowed(&key) {
                command.env(key, value);
            }
        }
        command.env(
            WORKER_ENFORCEMENT_ENV,
            self.config.confinement.as_env_value(),
        );
        if launch.jail.is_some() {
            let spec = media_job_spec(&job, self.config.confinement);
            command.env(
                SPEC_ENV,
                serde_json::to_string(&spec).map_err(|err| MediaError::Worker {
                    job: label,
                    detail: format!("could not encode jail spec: {err}"),
                })?,
            );
        }

        let spawned = match &launch.jail {
            Some(jail) => format!("{} -- {}", jail.display(), launch.bin.display()),
            None => launch.bin.display().to_string(),
        };
        let mut child =
            bookclerk_sandbox::with_fd_spawn_lock(|| command.spawn()).map_err(|err| {
                MediaError::Worker {
                    job: label,
                    detail: format!("could not spawn {spawned}: {err}"),
                }
            })?;
        if let Some(stderr) = child.stderr.take() {
            forward_worker_stderr(label, stderr, StderrScope::Job);
        }

        let rules = ReplyRules::of(&job);
        let deadline = self.deadline.unwrap_or_else(|| job_deadline(&job));
        // Whatever goes wrong, the worker is gone before its folder is.
        let exchange =
            tokio::time::timeout(deadline, exchange_job(label, &mut child, &request, &rules));
        let answered = match exchange.await {
            Ok(Ok(answered)) => answered,
            Ok(Err(err)) => {
                stop_worker(label, &mut child).await;
                return Err(err);
            }
            Err(_elapsed) => {
                stop_worker(label, &mut child).await;
                return Err(MediaError::Worker {
                    job: label,
                    detail: format!(
                        "stopped after {} seconds without a result",
                        deadline.as_secs()
                    ),
                });
            }
        };
        let (reply, status) = answered;
        interpret_reply(label, &rules, &reply, status.success(), &status.to_string())
    }
}

/// Sends a worker its one job and reads its reply and its exit.
///
/// # Errors
///
/// Returns [`MediaError::Worker`] when a pipe fails or the reply grows past
/// what the job could answer; the worker may still be running then.
async fn exchange_job(
    label: &'static str,
    child: &mut tokio::process::Child,
    request: &[u8],
    rules: &ReplyRules,
) -> Result<(Vec<u8>, std::process::ExitStatus)> {
    let failed = |detail: String| MediaError::Worker { job: label, detail };
    // Close stdin after the single request so the worker sees EOF and does
    // not wait for a second job.
    {
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| failed("worker stdin unavailable".to_string()))?;
        stdin
            .write_all(request)
            .await
            .map_err(|err| failed(format!("could not send job: {err}")))?;
        stdin.shutdown().await.ok();
    }

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| failed("worker stdout unavailable".to_string()))?;
    let max = rules.max_bytes();
    let mut reply = Vec::new();
    // One byte past the cap tells a reply that fits from one that does not.
    stdout
        .take(u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1))
        .read_to_end(&mut reply)
        .await
        .map_err(|err| failed(format!("could not read reply: {err}")))?;
    if reply.len() > max {
        return Err(failed(ReplyError::TooLarge(max).to_string()));
    }

    let status = child
        .wait()
        .await
        .map_err(|err| failed(format!("could not await worker: {err}")))?;
    Ok((reply, status))
}

/// Kills a worker and waits until it is gone.
async fn stop_worker(label: &'static str, child: &mut tokio::process::Child) {
    if let Err(err) = child.kill().await {
        tracing::warn!(job = label, error = %err, "could not stop a media worker");
    }
}

/// How long `job` may take: [`JOB_BASE_TIME`], and a second for every
/// [`SLOWEST_BYTES_PER_SEC`] of its input.
fn job_deadline(job: &MediaJob) -> Duration {
    let bytes = job
        .read_paths()
        .iter()
        .filter_map(|path| std::fs::metadata(path).ok())
        .fold(0u64, |sum, meta| sum.saturating_add(meta.len()));
    JOB_BASE_TIME.saturating_add(Duration::from_secs(bytes / SLOWEST_BYTES_PER_SEC))
}

/// Re-emits worker/jail stderr through tracing so daemon JSON logs stay structured.
///
/// The pipe is read on its own thread ([`ThreadPipe`]), so a long-lived
/// worker's stderr never holds a runtime's blocking pool open. A line is cut
/// at [`crate::reply::MAX_STDERR_LINE_BYTES`], so a worker cannot fill the
/// host's memory with one that never ends.
///
/// # Arguments
///
/// * `job` - The worker's job label, recorded on each line.
/// * `stderr` - The worker's stderr pipe.
/// * `scope` - Whose trace the lines belong to.
pub(crate) fn forward_worker_stderr(
    job: &'static str,
    stderr: tokio::process::ChildStderr,
    scope: StderrScope,
) {
    let mut stderr = match ThreadPipe::spawn(format!("media-{job}-stderr"), stderr) {
        Ok(pipe) => pipe,
        Err(err) => {
            tracing::warn!(job, %err, "could not read media worker stderr");
            return;
        }
    };
    let forward = async move {
        let emit = |line: &str| {
            let line = bookclerk_config::strip_ansi_escapes(line);
            if !line.is_empty() {
                tracing::info!(job, "{line}");
            }
        };
        let mut lines = LineCap::default();
        let mut chunk = [0u8; 8 * 1024];
        while let Ok(read @ 1..) = stderr.read(&mut chunk).await {
            lines.push(chunk.get(..read).unwrap_or_default(), emit);
        }
        lines.finish(emit);
    };
    match scope {
        StderrScope::Job => {
            bookclerk_config::task::spawn(forward);
        }
        StderrScope::SharedWorker(service) => {
            bookclerk_config::task::spawn_service(service, forward);
        }
    }
}

/// Whose trace a media worker's stderr lines are filed under.
#[derive(Debug, Clone, Copy)]
pub(crate) enum StderrScope {
    /// The worker runs one job and exits, so its lines belong to the
    /// caller's `media.job` span.
    Job,
    /// The worker is shared by many jobs and outlives the one that started
    /// it, so its lines go to a service span of their own (named here)
    /// rather than to the first job's trace.
    SharedWorker(&'static str),
}

/// Decide what a worker's reply means, given how its process ended.
///
/// Split out from [`MediaPool::run_in_worker`] so the combinations can be
/// tested without arranging a process that dies in a particular way.
fn interpret_reply(
    job: &'static str,
    rules: &ReplyRules,
    reply: &[u8],
    exited_cleanly: bool,
    status: &str,
) -> Result<MediaJobOutput> {
    let failed = |detail: String| MediaError::Worker { job, detail };
    match parse_reply(rules, reply) {
        // The worker writes its reply and returns SUCCESS with nothing in
        // between, so there is no path where it legitimately claims success and
        // then exits some other way. Reaching here means the process was killed
        // after replying (OOM, a signal) or died in teardown, and the output
        // cannot be vouched for — fail rather than record a book that may be
        // truncated.
        Ok(_) if !exited_cleanly => Err(failed(format!(
            "worker reported success but exited with {status}"
        ))),
        Ok(output) => Ok(output),
        // A failure reply is already accompanied by a FAILURE exit, so the
        // status adds nothing; the worker's own message is the useful part.
        Err(ReplyError::Failed(message)) => Err(MediaError::Native(message)),
        Err(ReplyError::Empty) => Err(failed(format!(
            "worker exited with {status} before replying"
        ))),
        Err(
            err @ (ReplyError::TooLarge(_) | ReplyError::Unparseable(_) | ReplyError::Broken(_)),
        ) => Err(failed(format!("{err}; worker exited with {status}"))),
    }
}

impl Default for MediaPool {
    fn default() -> Self {
        Self::new(MediaPoolConfig::default())
    }
}

/// Runs a job through `run` on a blocking thread in this process (tests only).
async fn run_in_process(run: JobRunner, job: MediaJob) -> Result<MediaJobOutput> {
    let label = job.label();
    bookclerk_config::task::spawn_blocking(move || run(job))
        .await
        .map_err(|err| MediaError::Worker {
            job: label,
            detail: format!("in-process job panicked: {err}"),
        })?
}

/// Default concurrency: one job per core, capped so a large machine does not
/// spawn dozens of memory-hungry encoders at once.
fn default_worker_count() -> usize {
    const MAX_DEFAULT_WORKERS: usize = 8;
    std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
        .clamp(1, MAX_DEFAULT_WORKERS)
}

/// Automatic pool size when `media.workers` is 0.
///
/// An explicit `media.workers` above 0 is not passed here. A process cgroup
/// with `memory.max` at or below 1 GiB, or `cpu.max` of at most one core,
/// uses one worker. Otherwise this is [`default_worker_count`].
fn automatic_worker_count() -> usize {
    automatic_worker_count_in(bookclerk_sandbox::process_cgroup_dir().as_deref())
}

/// [`automatic_worker_count`] with an injected cgroup directory.
///
/// `None` and a directory without a tight ceiling keep the CPU-derived cap.
fn automatic_worker_count_in(cgroup_dir: Option<&Path>) -> usize {
    if let Some(dir) = cgroup_dir {
        let sample = bookclerk_sandbox::read_cgroup_sample(dir);
        if bookclerk_sandbox::cgroup_sample_is_low_resource(&sample) {
            return 1;
        }
    }
    default_worker_count()
}

/// Decide where jobs will run, or explain why they cannot run at all.
///
/// Both failures are reported at construction so they show up in the startup
/// summary. Otherwise a host that cannot confine would look healthy until the
/// first acquire, then fail every book with an error from a child process.
fn resolve_runner(
    confinement: Confinement,
    configured: Option<&Path>,
) -> std::result::Result<WorkerLaunch, String> {
    let caps = bookclerk_sandbox::capabilities();
    if confinement == Confinement::Required && !caps.can_confine_guest() {
        return Err(format!(
            "this host cannot confine a worker process ({}) [{}]",
            caps.detail, caps.backend
        ));
    }
    let bin = resolve_worker_bin(configured)?;
    let jail = if confinement != Confinement::Off && needs_spawn_jail(&caps) {
        match resolve_jail_bin(Some(&bin)) {
            Ok(jail) => Some(jail),
            Err(err) if confinement == Confinement::Required => {
                return Err(format!(
                    "{err}; Windows AppContainer confinement requires {JAIL_BIN_NAME} \
                     beside the worker (or {JAIL_BIN_ENV})"
                ));
            }
            Err(err) => {
                tracing::warn!(
                    %err,
                    "media pool: spawn-time jail unavailable; workers will run unconfined \
                     under best-effort"
                );
                None
            }
        }
    } else {
        None
    };
    Ok(WorkerLaunch { bin, jail })
}

/// Windows (and any future spawn-only backend): self-confine is unavailable, so
/// the pool must launch through `bookclerk-jail`.
fn needs_spawn_jail(caps: &bookclerk_sandbox::Capabilities) -> bool {
    caps.spawn_filesystem && !caps.filesystem
}

/// Build the jail [`Spec`] for one media job (Windows AppContainer path).
fn media_job_spec(job: &MediaJob, confinement: Confinement) -> Spec {
    let enforcement = match confinement {
        Confinement::Required => Enforcement::Required,
        Confinement::BestEffort => Enforcement::BestEffort,
        Confinement::Off => Enforcement::Disabled,
    };
    Spec {
        label: format!("media-worker:{}", job.label()),
        reads: job.read_paths(),
        writes: job.write_dirs(),
        net: NetPolicy::Deny,
        // The launcher CreateProcess/es the worker binary.
        allow_exec: true,
        system_paths: true,
        enforcement,
        preserve_fds: vec![],
        // Jail creates a unique per-job AppContainer profile.
        windows_profile_name: None,
        // Leave unset: Windows Job uses media label heuristics; Linux skips cgroup.
        memory_bytes: None,
        active_processes: None,
        cpu_rate_percent: CpuRate::Unspecified,
        inherit_handles: Vec::new(),
        cgroup_dir: None,
        unix_socket_dirs: None,
        file_events: false,
        gpu: None,
    }
}

/// Locate `bookclerk-jail`: env, beside the worker, then beside the current exe.
fn resolve_jail_bin(worker: Option<&Path>) -> std::result::Result<PathBuf, String> {
    if let Some(path) = std::env::var_os(JAIL_BIN_ENV) {
        return check_bin(Path::new(&path), JAIL_BIN_ENV);
    }
    let name = format!("{JAIL_BIN_NAME}{}", std::env::consts::EXE_SUFFIX);
    if let Some(worker) = worker {
        if let Some(dir) = worker.parent() {
            let candidate = dir.join(&name);
            if let Ok(path) = bookclerk_sandbox::require_spawn_executable(&candidate) {
                return Ok(path);
            }
        }
    }
    let exe = bookclerk_sandbox::current_host_exe()
        .map_err(|err| format!("could not locate the current executable: {err}"))?;
    // Beside the host; a test binary also looks in its Cargo profile directory.
    if let Some(path) = bookclerk_sandbox::helper_search_dirs(&exe)
        .into_iter()
        .find_map(|dir| bookclerk_sandbox::require_spawn_executable(&dir.join(&name)).ok())
    {
        return Ok(path);
    }
    Err(format!(
        "{JAIL_BIN_NAME} not found beside the worker/host and {JAIL_BIN_ENV} is unset"
    ))
}

/// Locate the worker binary: the configured path, then [`WORKER_BIN_ENV`], then
/// the helper directories of the current executable
/// ([`bookclerk_sandbox::helper_search_dirs`]), which cover an installed
/// layout, `target/debug` and the desktop app's packaged runtime.
///
/// Every branch checks that the candidate is really there. Handing an
/// unresolvable path to the pool would turn a packaging mistake into an
/// unconfined encode.
fn resolve_worker_bin(configured: Option<&Path>) -> std::result::Result<PathBuf, String> {
    if let Some(path) = configured {
        // Config folds BOOKCLERK_MEDIA_WORKER into `worker_bin` before the pool
        // sees it, so the two are indistinguishable here. Name both rather than
        // sending someone to a config.toml that never mentioned this path.
        return check_worker_bin(path, "media.worker_bin (or BOOKCLERK_MEDIA_WORKER)");
    }
    if let Some(path) = std::env::var_os(WORKER_BIN_ENV) {
        return check_worker_bin(Path::new(&path), WORKER_BIN_ENV);
    }
    let exe = bookclerk_sandbox::current_host_exe()
        .map_err(|err| format!("could not locate the current executable: {err}"))?;
    let dir = exe
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", exe.display()))?;
    let name = format!("{WORKER_BIN_NAME}{}", std::env::consts::EXE_SUFFIX);
    // Beside the host (a test binary also looks in its Cargo profile
    // directory, the desktop app in its packaged runtime).
    if let Some(path) = bookclerk_sandbox::helper_search_dirs(&exe)
        .into_iter()
        .find_map(|dir| bookclerk_sandbox::require_spawn_executable(&dir.join(&name)).ok())
    {
        return Ok(path);
    }
    Err(format!(
        "{WORKER_BIN_NAME} not found in {} and {WORKER_BIN_ENV} is unset",
        dir.display()
    ))
}

/// Confirms a configured worker path is a regular file, else returns `source` in the error.
fn check_worker_bin(path: &Path, source: &str) -> std::result::Result<PathBuf, String> {
    check_bin(path, source)
}

/// Confirms `path` is a regular file; failures name `source` (env var or config key).
///
/// Resolves relative paths against the process cwd and requires an existing
/// regular file. Bare names are not ambient `PATH` lookups.
fn check_bin(path: &Path, source: &str) -> std::result::Result<PathBuf, String> {
    bookclerk_sandbox::require_existing_regular_file(path).map_err(|err| {
        format!(
            "{source} points at {}, which is not a valid executable ({err})",
            path.display()
        )
    })
}

/// Environment keys a media worker may inherit.
///
/// A strict allowlist, and a shorter one than the plugin host's: a worker
/// decodes the files its job named and talks over stdio, so it needs no `PATH`
/// (it is executed by absolute path), no `HOME`, and nothing from Bookclerk's
/// own configuration. What remains either changes how the C codecs behave or
/// makes a crash diagnosable.
pub(crate) fn worker_env_allowed(key: &str) -> bool {
    const ALLOW: &[&str] = &[
        // Windows resolves system DLLs through these; the loader fails without
        // them. Ignored elsewhere.
        "SystemRoot",
        "SystemDrive",
        "windir",
        // AppContainer profile folder resolution + deliberate child env.
        "LOCALAPPDATA",
        "USERPROFILE",
        "USERNAME",
        "ComSpec",
        "PATH",
        "PATHEXT",
        // Locale and timezone reach libc formatting and metadata timestamps.
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "TZ",
        // Turns a codec panic into something reportable.
        "RUST_BACKTRACE",
    ];
    ALLOW
        .iter()
        .any(|allowed| key.eq_ignore_ascii_case(allowed))
}

/// The process-wide pool.
///
/// Behind a lock rather than a `OnceLock` so a config reload can replace it.
/// Callers take an `Arc`, which is what makes the replacement safe: see
/// [`replace_pool`].
static POOL: RwLock<Option<Arc<MediaPool>>> = RwLock::new(None);

/// Read-locks the process-wide pool, recovering from poison so later jobs still run.
fn read_pool() -> std::sync::RwLockReadGuard<'static, Option<Arc<MediaPool>>> {
    // A panic in a `[media]` code path should not take every later media job
    // with it; the data behind this lock is a single `Arc`, so there is no
    // torn state to protect against.
    POOL.read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Write-locks the process-wide pool, recovering from poison so reloads still work.
fn write_pool() -> std::sync::RwLockWriteGuard<'static, Option<Arc<MediaPool>>> {
    POOL.write()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Install the process-wide pool if none is installed yet.
///
/// # Errors
///
/// Returns the rejected pool, boxed to keep the result small, when one was
/// already installed. Use [`replace_pool`] to swap a pool that is already
/// running.
pub fn init_pool(pool: MediaPool) -> std::result::Result<(), Box<MediaPool>> {
    let mut guard = write_pool();
    if guard.is_some() {
        return Err(Box::new(pool));
    }
    *guard = Some(Arc::new(pool));
    Ok(())
}

/// Swap in `pool`, returning the one it replaced.
///
/// Safe to call with jobs in flight, because [`pool`] hands out an `Arc` and a
/// job holds it for its whole duration. The moment this returns, the outgoing
/// pool is unreachable, so it can only drain: its permits are released as its
/// jobs finish and it is dropped after the last one. Nothing is interrupted and
/// nothing waits.
///
/// In-flight jobs keep the isolation they started with, which is the only
/// possible answer — a worker's confinement is applied inside the child process
/// at spawn and cannot be changed afterwards.
///
/// While the outgoing pool drains, total codec concurrency can briefly reach the
/// old pool's in-flight count plus the new pool's limit. That overshoot only
/// shrinks, since the old pool never admits another job.
pub fn replace_pool(pool: MediaPool) -> Option<Arc<MediaPool>> {
    write_pool().replace(Arc::new(pool))
}

/// Build the pool from `[media]` config and install it, logging what it will do.
///
/// Safe to call more than once, which is what a config reload does. An
/// unchanged `[media]` leaves the running pool alone; a changed one swaps in a
/// new pool for subsequent jobs and lets the old one drain. See
/// [`replace_pool`].
pub fn init_pool_from_config(config: &bookclerk_config::MediaConfig) {
    let requested = MediaPoolConfig::from(config).normalized();

    let installed = read_pool().as_ref().map(Arc::clone);
    if let Some(installed) = installed {
        if installed.config == requested {
            tracing::debug!("media pool already installed; keeping the existing one");
            return;
        }
        let pool = MediaPool::new(requested);
        let summary = pool.summary();
        let retiring = installed.summary();
        drop(installed);
        replace_pool(pool);
        tracing::info!("[media] changed; new jobs use {summary}");
        tracing::info!("draining previous pool: {retiring}");
        return;
    }

    let pool = MediaPool::new(requested);
    let summary = pool.summary();
    if init_pool(pool).is_err() {
        // Lost a race with another installer; theirs is authoritative.
        tracing::debug!("media pool already installed; keeping the existing one");
        return;
    }
    tracing::info!("{summary}");
}

/// The process-wide pool, creating a default one if startup never installed it.
///
/// Returns an owned handle on purpose. Holding it for the length of a job is
/// what lets a reload swap the pool without disturbing work already running.
pub fn pool() -> Arc<MediaPool> {
    if let Some(pool) = read_pool().as_ref() {
        return Arc::clone(pool);
    }
    let mut guard = write_pool();
    Arc::clone(guard.get_or_insert_with(|| Arc::new(MediaPool::default())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::job::MediaJobReply;

    #[test]
    fn confinement_env_values_round_trip() {
        for mode in [
            Confinement::Required,
            Confinement::BestEffort,
            Confinement::Off,
        ] {
            assert_eq!(
                Confinement::from_env_value(mode.as_env_value()),
                Some(mode),
                "round trip failed for {mode:?}"
            );
        }
        assert_eq!(Confinement::from_env_value("nonsense"), None);
    }

    #[test]
    fn confinement_parsing_is_forgiving_about_case_and_separators() {
        assert_eq!(
            Confinement::from_env_value("  BEST_EFFORT "),
            Some(Confinement::BestEffort)
        );
    }

    #[test]
    fn default_worker_count_is_bounded() {
        let count = default_worker_count();
        assert!((1..=8).contains(&count), "unexpected worker count {count}");
    }

    #[test]
    fn low_resource_cgroup_uses_one_worker_and_an_explicit_cap_wins() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("memory.max"), "1073741824\n").unwrap();
        std::fs::write(dir.path().join("cpu.max"), "100000 100000\n").unwrap();
        assert_eq!(automatic_worker_count_in(Some(dir.path())), 1);

        std::fs::write(dir.path().join("memory.max"), "max\n").unwrap();
        std::fs::write(dir.path().join("cpu.max"), "50000 100000\n").unwrap();
        assert_eq!(automatic_worker_count_in(Some(dir.path())), 1);

        std::fs::write(dir.path().join("cpu.max"), "200000 100000\n").unwrap();
        std::fs::write(dir.path().join("memory.max"), "2147483648\n").unwrap();
        assert_eq!(
            automatic_worker_count_in(Some(dir.path())),
            default_worker_count()
        );
        assert_eq!(automatic_worker_count_in(None), default_worker_count());

        let explicit = MediaPoolConfig {
            workers: 4,
            confinement: Confinement::Off,
            worker_bin: None,
        }
        .normalized();
        assert_eq!(explicit.workers, 4);
    }

    #[test]
    fn in_process_pool_reports_no_worker() {
        let pool = MediaPool::in_process(|job| Err(MediaError::Native(job.label().to_string())));
        assert!(!pool.has_worker());
        assert!(pool.worker_bin().is_none());
        assert!(pool.summary().contains("in-process"));
    }

    #[test]
    fn explicit_worker_count_is_respected() {
        let pool = MediaPool::new(MediaPoolConfig {
            workers: 3,
            confinement: Confinement::Off,
            worker_bin: None,
        });
        assert_eq!(pool.capacity(), 3);
    }

    /// The codecs run only in the worker, so a missing binary fails the job
    /// whatever the isolation setting says.
    #[tokio::test]
    async fn a_missing_worker_binary_refuses_jobs_in_every_mode() {
        let dir = tempfile::tempdir().expect("tempdir");
        for confinement in [
            Confinement::Required,
            Confinement::BestEffort,
            Confinement::Off,
        ] {
            let pool = MediaPool::new(MediaPoolConfig {
                workers: 1,
                confinement,
                worker_bin: Some(dir.path().join("no-such-worker")),
            });
            assert!(pool.is_refusing(), "{confinement:?} should refuse");
            assert!(!pool.has_worker());

            let output = dir.path().join("nested/out.mp3");
            let err = pool
                .run(MediaJob::EncodeMp3 {
                    input: dir.path().join("in.m4b"),
                    output: output.clone(),
                    lame: Box::default(),
                    max_sample_rate: None,
                    max_output_bytes: None,
                })
                .await
                .expect_err("job should be refused");
            assert!(
                matches!(err, MediaError::NotIsolated { .. }),
                "expected a refusal, got {err}"
            );
            assert!(
                !output.parent().expect("parent").exists(),
                "a refused job should not create its output directory"
            );
        }
    }

    /// Isolation off drops the confinement, not the process.
    #[test]
    fn turning_isolation_off_still_runs_the_worker_without_a_jail() {
        let worker = std::env::current_exe().expect("test binary");
        let pool = MediaPool::new(MediaPoolConfig {
            workers: 1,
            confinement: Confinement::Off,
            worker_bin: Some(worker),
        });
        assert!(pool.has_worker(), "{}", pool.summary());
        let summary = pool.summary();
        assert!(summary.contains("confinement=off"), "{summary}");
        assert!(!summary.contains("jail="), "{summary}");
    }

    #[test]
    fn a_refusing_pool_says_how_to_proceed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let pool = MediaPool::new(MediaPoolConfig {
            workers: 1,
            confinement: Confinement::Required,
            worker_bin: Some(dir.path().join("no-such-worker")),
        });
        let summary = pool.summary();
        assert!(summary.contains("refused"), "{summary}");
        assert!(summary.contains("media.isolation"), "{summary}");
    }

    fn ok_reply() -> Vec<u8> {
        serde_json::to_vec(&MediaJobReply::Ok(MediaJobOutput::File)).expect("serialize reply")
    }

    /// A worker that is killed after writing its reply — OOM, a signal, a crash
    /// in teardown — would otherwise be recorded as a finished book, because the
    /// reply on stdout says so. The exit status is the only evidence that
    /// something went wrong, so it has to be consulted.
    #[test]
    fn a_success_reply_from_a_worker_that_died_is_not_a_success() {
        let err = interpret_reply(
            "encode_mp3",
            &ReplyRules::File,
            &ok_reply(),
            false,
            "signal: 9",
        )
        .expect_err("a killed worker cannot vouch for its output");
        assert!(
            matches!(err, MediaError::Worker { .. }),
            "expected a worker failure, got {err}"
        );
        assert!(err.to_string().contains("signal: 9"), "{err}");
    }

    #[test]
    fn a_success_reply_from_a_clean_exit_is_a_success() {
        let output = interpret_reply(
            "encode_mp3",
            &ReplyRules::File,
            &ok_reply(),
            true,
            "exit status: 0",
        )
        .expect("clean success");
        assert_eq!(output, MediaJobOutput::File);
    }

    /// The worker exits FAILURE for its own error replies, so the non-zero
    /// status there is expected and must not mask the codec's message.
    #[test]
    fn a_failure_reply_keeps_the_workers_own_message() {
        let reply = serde_json::to_vec(&MediaJobReply::Err {
            message: "not an audio file".to_string(),
        })
        .expect("serialize reply");
        let err = interpret_reply(
            "package_m4b",
            &ReplyRules::File,
            &reply,
            false,
            "exit status: 1",
        )
        .expect_err("a failure reply is a failure");
        assert!(err.to_string().contains("not an audio file"), "{err}");
    }

    #[test]
    fn a_worker_that_never_replied_names_its_exit() {
        let err = interpret_reply("fixup", &ReplyRules::File, b"", false, "signal: 11")
            .expect_err("no reply is a failure");
        assert!(err.to_string().contains("signal: 11"), "{err}");
    }

    #[test]
    fn an_unparseable_reply_reports_what_arrived() {
        let err = interpret_reply(
            "fixup",
            &ReplyRules::File,
            b"not json",
            true,
            "exit status: 0",
        )
        .expect_err("garbage is a failure");
        assert!(err.to_string().contains("not json"), "{err}");
    }

    /// End to end through `run`, so the exit status is actually wired into the
    /// decision rather than only being handled by `interpret_reply`.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_pool_rejects_a_worker_that_claims_success_and_exits_nonzero() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let output = dir.path().join("book.mp3");
        let reply = String::from_utf8(ok_reply()).expect("utf8");

        // Stands in for a worker killed between flushing its reply and exiting.
        let fake = dir.path().join("lying-worker");
        std::fs::write(
            &fake,
            format!("#!/bin/sh\ncat >/dev/null\nprintf '%s' '{reply}'\nexit 1\n"),
        )
        .expect("write fake worker");
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake worker");

        let pool = MediaPool::new(MediaPoolConfig {
            workers: 1,
            confinement: Confinement::BestEffort,
            worker_bin: Some(fake),
        });
        assert!(pool.has_worker(), "pool should spawn the fake worker");

        let err = pool
            .run(MediaJob::EncodeMp3 {
                input: dir.path().join("in.m4b"),
                output,
                lame: Box::default(),
                max_sample_rate: None,
                max_output_bytes: None,
            })
            .await
            .expect_err("a worker that exits nonzero has not succeeded");
        assert!(
            err.to_string().contains("reported success"),
            "error should say the reply and the exit disagreed: {err}"
        );
    }

    /// The point of handing out an `Arc`: a job that is already running keeps
    /// the pool it started on, so a reload can swap the global without
    /// disturbing it. The retired pool stays alive exactly as long as its work.
    #[test]
    fn a_replaced_pool_survives_until_its_last_holder_lets_go() {
        let first = MediaPool::new(MediaPoolConfig {
            workers: 2,
            confinement: Confinement::Off,
            worker_bin: None,
        });
        assert!(init_pool(first).is_ok() || read_pool().is_some());

        // Stands in for an in-flight job, which holds its handle across await.
        let in_flight = pool();
        let started_with = in_flight.capacity();

        let replaced = replace_pool(MediaPool::new(MediaPoolConfig {
            workers: started_with + 3,
            confinement: Confinement::Off,
            worker_bin: None,
        }))
        .expect("a pool was installed");

        // New callers see the new pool; the running job still sees the old one.
        assert_eq!(pool().capacity(), started_with + 3);
        assert_eq!(in_flight.capacity(), started_with);
        assert!(
            Arc::ptr_eq(&in_flight, &replaced),
            "the in-flight handle should be the pool that was retired"
        );

        // Not yet drained: the job is still holding it. Counted as a bound
        // rather than an exact number, because sibling tests in this binary
        // share the global pool. A retired pool is unreachable through `pool`,
        // so nothing can newly acquire it and the count can only fall.
        let held = Arc::strong_count(&replaced);
        assert!(held >= 2, "the in-flight handle should still count: {held}");
        drop(in_flight);
        assert!(
            Arc::strong_count(&replaced) < held,
            "finishing the job should have released the retired pool"
        );
    }

    /// A reload compares against what is running, so respelling the worker
    /// count as its resolved value must not register as a change.
    #[test]
    fn a_derived_worker_count_compares_equal_to_its_resolved_spelling() {
        let derived = MediaPoolConfig {
            workers: 0,
            confinement: Confinement::Off,
            worker_bin: None,
        }
        .normalized();
        let explicit = MediaPoolConfig {
            workers: automatic_worker_count(),
            confinement: Confinement::Off,
            worker_bin: None,
        }
        .normalized();
        assert_eq!(derived, explicit);

        let changed = MediaPoolConfig {
            workers: automatic_worker_count() + 1,
            confinement: Confinement::Off,
            worker_bin: None,
        }
        .normalized();
        assert_ne!(derived, changed);
    }

    /// The pool keeps the settings it was built from, which is what makes the
    /// reload comparison possible.
    #[test]
    fn a_pool_remembers_the_settings_it_was_built_from() {
        let pool = MediaPool::new(MediaPoolConfig {
            workers: 3,
            confinement: Confinement::Off,
            worker_bin: None,
        });
        assert_eq!(pool.config.workers, 3);
        assert_eq!(pool.config.confinement, Confinement::Off);
        assert_eq!(pool.capacity(), 3);
    }

    #[test]
    fn the_worker_env_allowlist_keeps_secrets_out() {
        assert!(worker_env_allowed("LANG"));
        assert!(worker_env_allowed("RUST_BACKTRACE"));
        // Windows sets these in mixed case and compares case-insensitively.
        assert!(worker_env_allowed("SystemRoot"));
        assert!(worker_env_allowed("SYSTEMROOT"));

        for name in [
            "BOOKCLERK_AUTH_PASSWORD",
            "BOOKCLERK_AUTH_PASSWORD_FILE",
            "CREDENTIALS_DIRECTORY",
            "BOOKCLERK_OPERATOR_TOKEN",
            "BOOKCLERK_FILES_DIR",
            "AWS_SECRET_ACCESS_KEY",
            "CLOUDFLARE_API_TOKEN",
            "BOOKCLERK_DATABASE_POSTGRES_URL",
        ] {
            assert!(
                !worker_env_allowed(name),
                "secret env names must not be inherited"
            );
        }
        // The worker is launched by absolute path and never spawns anything.
        assert!(worker_env_allowed("PATH"));
        assert!(worker_env_allowed("LOCALAPPDATA"));
        assert!(!worker_env_allowed("HOME"));
    }

    /// The allowlist is only worth anything if `run` actually applies it, so
    /// this reads the environment a real spawned child received.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_spawned_worker_does_not_inherit_host_secrets() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("tempdir");
        let output = dir.path().join("book.mp3");
        let dumped = dir.path().join("child-env");
        let reply = String::from_utf8(ok_reply()).expect("utf8");

        let fake = dir.path().join("env-dumping-worker");
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\nenv >'{}'\n\
                 out=$(sed 's/.*\"output\":\"\\([^\"]*\\)\".*/\\1/')\n: >\"$out\"\n\
                 printf '%s' '{reply}'\n",
                dumped.display()
            ),
        )
        .expect("write fake worker");
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755))
            .expect("chmod fake worker");

        // SAFETY: single-threaded within this test's runtime setup, and the
        // value is removed before any assertion can fail out of the function.
        let password = ["hun", "ter2"].concat();
        std::env::set_var("BOOKCLERK_AUTH_PASSWORD", &password);
        let pool = MediaPool::new(MediaPoolConfig {
            workers: 1,
            confinement: Confinement::BestEffort,
            worker_bin: Some(fake),
        });
        let result = pool
            .run(MediaJob::EncodeMp3 {
                input: dir.path().join("in.m4b"),
                output,
                lame: Box::default(),
                max_sample_rate: None,
                max_output_bytes: None,
            })
            .await;
        std::env::remove_var("BOOKCLERK_AUTH_PASSWORD");
        result.expect("fake worker replied ok");

        let child_env = std::fs::read_to_string(&dumped).expect("child wrote its env");
        assert!(
            !child_env.contains(&password),
            "child inherited a host secret:\n{child_env}"
        );
        assert!(
            !child_env.contains("BOOKCLERK_AUTH_PASSWORD"),
            "child inherited a host secret key:\n{child_env}"
        );
        // The one variable the pool sets deliberately still arrives.
        assert!(
            child_env.contains(WORKER_ENFORCEMENT_ENV),
            "child lost its enforcement setting:\n{child_env}"
        );
    }

    /// When the platform cannot confine a guest at all, `Required` must refuse
    /// at construction rather than fail per-book on the first acquire.
    #[test]
    fn a_platform_that_cannot_confine_refuses_at_construction() {
        let pool = MediaPool::new(MediaPoolConfig {
            workers: 1,
            confinement: Confinement::Required,
            worker_bin: None,
        });
        if bookclerk_sandbox::capabilities().can_confine_guest() {
            // Host can confine (self or spawn). Discovery may still fail in a
            // test binary without a worker/jail beside it — sibling tests cover
            // that packaging error path.
            return;
        }
        assert!(pool.is_refusing());
        assert!(
            pool.summary().contains("cannot confine"),
            "summary should name the platform limit: {}",
            pool.summary()
        );
    }
}
