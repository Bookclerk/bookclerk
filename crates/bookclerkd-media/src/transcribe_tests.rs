//! Tests for the `transcribe` job.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use bookclerk_integrations::{Integration, IntegrationContext, IntegrationHealth};
use bookclerk_library::{AudioStream, FileProbe, NewBook};
use bookclerk_media::{Confinement, MediaPoolConfig};
use bookclerk_plugin_abi::ai::speech_samples;
use bookclerk_plugin_abi::{
    AiModel, AiModelList, AiOutput, AiRunOk, AiSpeechWord, DomainEvent, EventResult, PluginError,
};

use super::*;

/// The storefront's provenance-qualified key, as listings record it.
pub(super) const PLUGIN: &str = "platform:bookclerk/audible";

/// A cutoff after every row a test writes.
const LATER: &str = "9999-01-01T00:00:00Z";

/// Held by a test while it runs walks: the scheduled walk's place and
/// its wait are the process's, so two tests walking at once would read
/// each other's.
pub(super) static WALKS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Ninety seconds of 8 kHz mono WAV: four seconds of a tone, then a
/// second of silence, over and over, as a reading with pauses.
pub(super) fn wav() -> Vec<u8> {
    let frames = 720_000_u32;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + frames * 2).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    for value in [16_u32, 0x0001_0001, 8_000, 16_000, 0x0010_0002] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(frames * 2).to_le_bytes());
    for frame in 0..frames {
        let spoken = frame % 40_000 < 32_000;
        let phase = f64::from(frame) * 220.0 * std::f64::consts::TAU / 8_000.0;
        #[allow(clippy::cast_possible_truncation)]
        let sample = if spoken {
            (phase.sin() * 8_000.0) as i16
        } else {
            0
        };
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// A model plugin serving one speech-to-text model that writes a new
/// word for every half second it is given.
pub(super) struct FakeSpeech {
    /// Words written so far.
    words: AtomicUsize,
    /// Runs so far.
    runs: AtomicUsize,
    /// Runs that carried no hints.
    unhinted: AtomicUsize,
    /// The hints of the last run that carried any.
    hints: Mutex<Vec<String>>,
    /// Whether a run that carries hints answers with its first hint.
    echoes: AtomicBool,
    /// The revision it answers with when it differs from the listing.
    answers_as: Mutex<Option<String>>,
    /// The edition someone asks a full transcript of during the next run.
    asks: Mutex<Option<(LibraryStore, String)>>,
}

impl FakeSpeech {
    /// A model at revision `r1`.
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            words: AtomicUsize::new(0),
            runs: AtomicUsize::new(0),
            unhinted: AtomicUsize::new(0),
            hints: Mutex::new(Vec::new()),
            echoes: AtomicBool::new(false),
            answers_as: Mutex::new(None),
            asks: Mutex::new(None),
        })
    }
}

#[async_trait]
impl Integration for FakeSpeech {
    fn id(&self) -> &str {
        "speech"
    }

    async fn start(&self, _ctx: IntegrationContext) -> bookclerk_integrations::Result<()> {
        Ok(())
    }

    async fn deliver_domain_event(
        &self,
        _event: DomainEvent,
    ) -> bookclerk_integrations::Result<EventResult> {
        Ok(EventResult::Ack)
    }

    async fn health(&self) -> bookclerk_integrations::Result<IntegrationHealth> {
        Ok(IntegrationHealth {
            id: "speech".into(),
            enabled: true,
            ok: true,
            detail: None,
        })
    }

    fn supports_ai(&self) -> bool {
        true
    }

    async fn ai_models(&self) -> Result<AiModelList, PluginError> {
        Ok(AiModelList {
            models: vec![AiModel {
                model_id: "tiny".into(),
                task: AiTask::SpeechToText,
                revision: "r1".into(),
                dimensions: None,
                max_tokens: None,
                languages: vec!["en".into()],
                max_audio_ms: Some(30_000),
                word_times: true,
            }],
        })
    }

    async fn ai_run(&self, params: AiRunParams) -> Result<AiRunOk, PluginError> {
        let input = params.input.speech_to_text;
        self.runs.fetch_add(1, Ordering::SeqCst);
        let asked = self.asks.lock().unwrap().take();
        if let Some((library, edition)) = asked {
            library.request_full_transcript(&edition).await.unwrap();
        }
        if input.hints.is_empty() {
            self.unhinted.fetch_add(1, Ordering::SeqCst);
        } else {
            *self.hints.lock().unwrap() = input.hints.clone();
        }
        let halves = speech_samples(&input.audio).len() / 8_000;
        let mut words = Vec::new();
        for half in 0..u32::try_from(halves).unwrap() {
            let n = self.words.fetch_add(1, Ordering::SeqCst);
            words.push(AiSpeechWord {
                text: format!("word{n}"),
                start_ms: half * 500,
                end_ms: half * 500 + 400,
            });
        }
        let mut text = words
            .iter()
            .map(|word| word.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        if self.echoes.load(Ordering::SeqCst) && !input.hints.is_empty() {
            text = input.hints[0].clone();
            words.clear();
        }
        Ok(AiRunOk {
            output: AiOutput {
                text_embeddings: Default::default(),
                speech_to_text: AiSpeechToTextOutput {
                    text,
                    words,
                    language: Some("en".into()),
                    revision: self
                        .answers_as
                        .lock()
                        .unwrap()
                        .clone()
                        .unwrap_or_else(|| "r1".into()),
                    confidence: Some(90),
                },
            },
            model: None,
        })
    }
}

/// Adds a book called `title` whose one audio file is `bytes` at
/// `<title>/<title>.<ext>` on `local`, probed as ninety seconds long.
pub(super) async fn add_book(
    library: &LibraryStore,
    storage: &Path,
    title: &str,
    ext: &str,
    bytes: &[u8],
) -> String {
    let book = library
        .upsert_book(&NewBook {
            plugin_key: PLUGIN.to_string(),
            authors: Some("Jane Austen".into()),
            ..NewBook::minimal(format!("B0{title}"), "acct", "us", title)
        })
        .await
        .expect("book");
    let edition = library
        .edition_of_holding(&book.holding_id)
        .await
        .expect("read")
        .expect("edition");
    let key = format!("{title}/{title}.{ext}");
    std::fs::create_dir_all(storage.join(title)).expect("dir");
    std::fs::write(storage.join(&key), bytes).expect("write");
    assert!(library
        .record_edition_file(
            "local",
            &key,
            &FileOwner::Edition(edition.clone()),
            FileRole::Audio
        )
        .await
        .expect("record"));
    let unprobed = library
        .unprobed_audio_files(&["local".to_string()], LATER, None, 100)
        .await
        .expect("read")
        .into_iter()
        .find(|file| file.storage_key == key)
        .expect("unprobed");
    let probe = FileProbe {
        content_type: "audio/wav".to_string(),
        bitrate_kbps: Some(128),
        lossless: true,
        source_store: None,
    };
    let stream = AudioStream {
        duration_ms: Some(90_000),
        ..AudioStream::default()
    };
    assert!(library
        .set_backfilled_file_probe(&unprobed, &probe, std::slice::from_ref(&stream))
        .await
        .expect("probe"));
    edition
}

/// A probe that says the node is busy from its `from`th call on (from 1).
pub(super) fn busy_from(from: usize) -> LoadProbe {
    let calls = AtomicUsize::new(0);
    Arc::new(move || calls.fetch_add(1, Ordering::SeqCst) + 1 >= from)
}

/// The transcript file stored for the audio at `key`.
fn stored(storage: &Path, key: &str) -> Transcript {
    let bytes = std::fs::read(storage.join(format!("{key}{TRANSCRIPT_SUFFIX}"))).expect("file");
    Transcript::parse(&bytes).expect("a transcript file")
}

/// The walk transcribes the books on this node through the media worker
/// and the model, gives way and continues, and the heartbeat queues it
/// only while there is something it may do.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::too_many_lines)]
async fn the_walk_transcribes_stored_books() {
    let _walks = WALKS.lock().await;
    let files = tempfile::tempdir().expect("tempdir");
    let storage = tempfile::tempdir().expect("tempdir");
    let scratch = tempfile::tempdir().expect("tempdir");
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    crate::node_api::uploads::set_test_destination(files.path(), storage.path());
    library
        .upsert_account(PLUGIN, "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let audio = wav();
    let heard = add_book(&library, storage.path(), "Heard", "wav", &audio).await;
    let broken = add_book(&library, storage.path(), "Broken", "mp3", &[9_u8; 2048]).await;
    let admitted = || async {
        let key =
            JobKind::Transcribe.dedup_key(&job_payload("node-a", None, JobTrigger::Scheduler));
        library
            .job_admitted_since(&key, Utc::now() - chrono::Duration::minutes(1))
            .await
            .expect("read")
    };
    let no_worker = bookclerk_codecs::in_process_pool();
    let walk_with = |pool, slice, load: Option<LoadProbe>| Walk {
        pool,
        checkpoints: scratch.path(),
        settle: Duration::ZERO,
        slice,
        load,
        load_every: Duration::ZERO,
        fresh: false,
    };

    // Without a speech model nothing is queued, and a walk holds off the
    // next.
    queue_transcribe_settled(&state, "node-a", false, Duration::ZERO).await;
    assert!(!admitted().await);
    let summary = walk_transcripts(&state, None, &walk_with(&no_worker, None, None))
        .await
        .expect("walk");
    assert!(summary.ends_with("no speech-to-text model"), "{summary}");
    assert!(idle());
    set_idle_until(None);
    // A walk someone asked for finds no model either, and leaves the
    // scheduled walk's wait alone.
    let asked_walk = Walk {
        fresh: true,
        ..walk_with(&no_worker, None, None)
    };
    let summary = walk_transcripts(&state, None, &asked_walk)
        .await
        .expect("walk");
    assert!(summary.ends_with("no speech-to-text model"), "{summary}");
    assert!(!idle());

    let model = FakeSpeech::new();
    state
        .integrations
        .write()
        .await
        .register(Arc::clone(&model) as Arc<dyn Integration>);

    // Audio written just now is still settling; a busy node waits; with
    // the setting off nothing is queued and a queued walk does nothing.
    queue_transcribe_if_due(&state, "node-a", Some(0), 4_000).await;
    assert!(!admitted().await);
    queue_transcribe_settled(&state, "node-a", true, Duration::ZERO).await;
    assert!(!admitted().await);
    state.config.write().await.media.transcripts = Transcripts::Off;
    queue_transcribe_settled(&state, "node-a", false, Duration::ZERO).await;
    assert!(!admitted().await);
    let scheduled = job_payload("node-a", None, JobTrigger::Scheduler);
    assert_eq!(
        run_transcribe(&state, &scheduled, None).await.expect("run"),
        "transcripts are turned off"
    );
    // An operator's job for an edition with no audio here says so, also
    // with the setting off.
    let asked = job_payload("node-a", Some("no-such-edition"), JobTrigger::Api);
    let refused = run_transcribe(&state, &asked, None)
        .await
        .expect_err("no copy");
    assert!(refused.to_string().contains("no whole copy"), "{refused}");

    // With `always` a busy node queues one walk too, which absorbs
    // another.
    state.config.write().await.media.transcripts = Transcripts::Always;
    queue_transcribe_settled(&state, "node-a", true, Duration::ZERO).await;
    assert!(admitted().await);
    let AdmitJob::Duplicate(_) = enqueue_transcribe(&state, "node-a", None, JobTrigger::Scheduler)
        .await
        .expect("admit")
    else {
        panic!("the queued walk absorbs another");
    };
    // An operator's job for one edition is its own job.
    let AdmitJob::Created(_) = enqueue_transcribe(&state, "node-a", Some(&heard), JobTrigger::Api)
        .await
        .expect("admit")
    else {
        panic!("a job for one edition is queued beside the walk");
    };
    state.config.write().await.media.transcripts = Transcripts::Idle;

    // Without a media worker nothing is decoded here, and the node holds
    // off the next walk.
    let summary = walk_transcripts(&state, None, &walk_with(&no_worker, None, None))
        .await
        .expect("walk");
    assert!(summary.ends_with("no confined media worker"), "{summary}");
    assert!(idle());
    queue_transcribe_settled(&state, "node-a", false, Duration::ZERO).await;
    set_idle_until(None);
    assert_eq!(
        take_pass(),
        Pass {
            stage: Stage::Unheard,
            ..Pass::default()
        }
    );
    assert_eq!(model.runs.load(Ordering::SeqCst), 0);

    let pool = MediaPool::new(MediaPoolConfig {
        workers: 1,
        confinement: Confinement::BestEffort,
        worker_bin: None,
    });
    if !pool.has_worker() {
        assert!(
            std::env::var_os("BOOKCLERK_REQUIRE_TEST_GUESTS").is_none(),
            "the media worker is not built"
        );
        return;
    }

    // A slice that is already over, and a node that is busy, hear
    // nothing and leave the rest.
    let summary = walk_transcripts(&state, None, &walk_with(&pool, Some(Duration::ZERO), None))
        .await
        .expect("walk");
    assert!(
        summary.starts_with("0 book(s) transcribed") && summary.ends_with("; more remain"),
        "{summary}"
    );
    let summary = walk_transcripts(&state, None, &walk_with(&pool, None, Some(busy_from(1))))
        .await
        .expect("walk");
    assert!(
        summary.ends_with("the node is busy; more remain"),
        "{summary}"
    );
    assert!(!idle(), "a slice that gave way is continued");
    assert_eq!(model.runs.load(Ordering::SeqCst), 0);
    assert!(library
        .edition_transcript(&heard)
        .await
        .expect("read")
        .is_empty());

    // A walk that is left alone transcribes the readable book and
    // records the other as unreadable.
    let summary = walk_transcripts(
        &state,
        None,
        &walk_with(&pool, Some(SLICE), Some(busy_from(usize::MAX))),
    )
    .await
    .expect("walk");
    assert_eq!(
        summary,
        "1 book(s) transcribed, 1 could not be decoded, 0 left for later, 0 changed; done"
    );
    assert!(!idle());
    let rows = library.edition_transcript(&heard).await.expect("read");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.storage_key, "Heard/Heard.wav");
    assert_eq!(
        row.transcript_key.as_deref(),
        Some("Heard/Heard.wav.transcript.jsonl")
    );
    assert!(row.readable);
    assert_eq!(
        (row.mode, row.model.as_str(), row.revision.as_str()),
        (Mode::Sample, "@speech/tiny", "r1")
    );
    assert_eq!(
        (row.offset_ms, row.duration_ms, row.covered_ms),
        (0, 90_000, 90_000)
    );
    let transcript = stored(storage.path(), "Heard/Heard.wav");
    assert_eq!(transcript.header.model, "@speech/tiny");
    assert_eq!(transcript.header.mode, Mode::Sample);
    assert_eq!(transcript.header.covered, vec![(0, 90_000)]);
    assert_eq!(transcript.header.language.as_deref(), Some("en"));
    assert!(transcript.header.word_times);
    assert_eq!(row.words, transcript.word_count());
    // A word every half second of the ninety, give or take the edges of
    // each stretch.
    assert!((150..=180).contains(&row.words), "{}", row.words);
    assert!(
        transcript.stretches.len() >= 3,
        "{}",
        transcript.stretches.len()
    );
    assert!(transcript.stretches.iter().all(
        |stretch| stretch.end_ms - stretch.start_ms <= 25_000 && stretch.confidence == Some(90)
    ));
    let last = transcript.stretches.last().expect("stretches");
    assert!((85_000..=90_000).contains(&last.end_ms), "{}", last.end_ms);
    // The model was told the book's names.
    let hints = model.hints.lock().unwrap().clone();
    assert!(hints.iter().any(|hint| hint == "Heard"), "{hints:?}");
    assert!(hints.iter().any(|hint| hint == "Jane Austen"), "{hints:?}");
    assert_eq!(model.unhinted.load(Ordering::SeqCst), 0);
    // The transcript file is one of the edition's files.
    let file = library
        .edition_file("local", "Heard/Heard.wav.transcript.jsonl")
        .await
        .expect("read")
        .expect("recorded");
    assert_eq!(file.role, FileRole::Transcript);
    assert_eq!(file.owner, FileOwner::Edition(heard.clone()));
    let rows = library.edition_transcript(&broken).await.expect("read");
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].readable && rows[0].transcript_key.is_none());
    assert!(!storage
        .path()
        .join("Broken/Broken.mp3.transcript.jsonl")
        .exists());

    // Nothing is left, so the heartbeat queues nothing more and a second
    // walk has nothing to read.
    let runs = model.runs.load(Ordering::SeqCst);
    let summary = walk_transcripts(&state, None, &walk_with(&pool, None, None))
        .await
        .expect("walk");
    assert!(
        summary.starts_with("0 book(s) transcribed, 0 could not"),
        "{summary}"
    );
    assert_eq!(model.runs.load(Ordering::SeqCst), runs);

    // A full transcript someone asked for is made first. The walk gives
    // way in the middle of the book when the node gets busy, keeps what
    // it heard, and the next slice continues after it.
    let whole = add_book(&library, storage.path(), "Whole", "wav", &audio).await;
    assert!(library.request_full_transcript(&whole).await.expect("ask"));
    let summary = walk_transcripts(&state, None, &walk_with(&pool, None, Some(busy_from(3))))
        .await
        .expect("walk");
    assert!(
        summary.ends_with("the node is busy; more remain"),
        "{summary}"
    );
    let kept: Checkpoint = serde_json::from_slice(
        &std::fs::read(checkpoint_path(scratch.path(), &whole)).expect("kept"),
    )
    .expect("a checkpoint");
    assert_eq!(kept.plan.mode, Mode::Full);
    assert_eq!(kept.spans_done, 0);
    let resume_ms = kept.resume_ms.expect("stopped inside the span");
    assert!((15_000..=75_000).contains(&resume_ms), "{resume_ms}");
    let heard_so_far = kept.heard[0].stretches.clone();
    assert!(!heard_so_far.is_empty());
    assert!(library
        .edition_transcript(&whole)
        .await
        .expect("read")
        .is_empty());
    let before = model.runs.load(Ordering::SeqCst);
    let summary = walk_transcripts(&state, None, &walk_with(&pool, None, None))
        .await
        .expect("walk");
    assert!(summary.starts_with("1 book(s) transcribed"), "{summary}");
    assert!(!checkpoint_path(scratch.path(), &whole).exists());
    let rows = library.edition_transcript(&whole).await.expect("read");
    assert_eq!(rows[0].mode, Mode::Full);
    let transcript = stored(storage.path(), "Whole/Whole.wav");
    assert_eq!(transcript.header.mode, Mode::Full);
    // What the first slice heard is in the file as it was, and the
    // second slice ran the model only on the rest.
    assert_eq!(transcript.stretches[..heard_so_far.len()], heard_so_far[..]);
    assert!(transcript.stretches.len() > heard_so_far.len());
    assert!(model.runs.load(Ordering::SeqCst) - before < transcript.stretches.len() + 1);
    assert!(library
        .full_transcripts_wanted(&["local".to_string()], None, 10)
        .await
        .expect("read")
        .is_empty());

    // An operator's job for one edition runs to its end and replaces the
    // transcript: in full when one was asked for, sampled otherwise.
    let summary = transcribe_edition(&state, None, &walk_with(&pool, None, None), &whole)
        .await
        .expect("run");
    assert_eq!(summary, "transcribed (full)");
    let summary = transcribe_edition(&state, None, &walk_with(&pool, None, None), &heard)
        .await
        .expect("run");
    assert_eq!(summary, "transcribed (sample)");
    let summary = transcribe_edition(&state, None, &walk_with(&pool, None, None), &broken)
        .await
        .expect("run");
    assert_eq!(summary, "the audio could not be decoded");
    let paused = transcribe_edition(
        &state,
        None,
        &walk_with(&pool, Some(Duration::ZERO), None),
        &heard,
    )
    .await
    .expect("run");
    assert_eq!(paused, "paused; more remains");
    let failed = transcribe_edition(&state, None, &walk_with(&no_worker, None, None), &heard)
        .await
        .expect_err("no worker");
    assert_eq!(failed.to_string(), "no confined media worker");

    // A full transcript asked for while the job hears the sample is
    // made by the same job, which is the one the request was folded into.
    let asked = add_book(&library, storage.path(), "Asked", "wav", &audio).await;
    *model.asks.lock().unwrap() = Some((library.clone(), asked.clone()));
    let summary = transcribe_edition(&state, None, &walk_with(&pool, None, None), &asked)
        .await
        .expect("run");
    assert_eq!(summary, "transcribed (full)");
    let rows = library.edition_transcript(&asked).await.expect("read");
    assert!(rows.iter().all(|row| row.mode == Mode::Full));

    // A sample heard beside it, as a walk that had picked the book
    // before would, does not take the place of the full transcript.
    let destinations = owner_destinations(&state).await.expect("destinations");
    let speech = Speech::current(&state.deployment_runtime().ai)
        .await
        .expect("a model");
    let beside = walk_with(&pool, None, None);
    let job = Job {
        library: &library,
        destinations: &destinations,
        pool: beside.pool,
        speech: &speech,
        checkpoints: beside.checkpoints,
        waits: false,
    };
    let heard_beside = job
        .edition(
            &asked,
            Mode::Sample,
            &mut Pace::new(None, &library, &beside),
        )
        .await
        .expect("run");
    assert!(matches!(heard_beside, Heard::Stored));
    let rows = library.edition_transcript(&asked).await.expect("read");
    assert!(!rows.is_empty() && rows.iter().all(|row| row.mode == Mode::Full));

    // Text that only says the hints back is not kept: the stretch is run
    // again in shorter pieces without hints.
    model.echoes.store(true, Ordering::SeqCst);
    let echoed = add_book(&library, storage.path(), "Echoed", "wav", &audio).await;
    let summary = walk_transcripts(&state, None, &walk_with(&pool, None, None))
        .await
        .expect("walk");
    assert!(summary.starts_with("1 book(s) transcribed"), "{summary}");
    assert!(model.unhinted.load(Ordering::SeqCst) > 0);
    let transcript = stored(storage.path(), "Echoed/Echoed.wav");
    assert!(transcript
        .stretches
        .iter()
        .all(|stretch| stretch.text.starts_with("word")
            && stretch.end_ms - stretch.start_ms <= 12_500));
    assert!(!library
        .edition_transcript(&echoed)
        .await
        .expect("read")
        .is_empty());
    model.echoes.store(false, Ordering::SeqCst);

    // A model that changes while a book is transcribed leaves the book
    // for later; a pass that only left books holds off the next.
    *model.answers_as.lock().unwrap() = Some("r2".into());
    let later = add_book(&library, storage.path(), "Later", "wav", &audio).await;
    let summary = walk_transcripts(&state, None, &walk_with(&pool, None, None))
        .await
        .expect("walk");
    assert_eq!(
        summary,
        "0 book(s) transcribed, 0 could not be decoded, 1 left for later, 0 changed; done"
    );
    assert!(library
        .edition_transcript(&later)
        .await
        .expect("read")
        .is_empty());
    assert!(idle());
    set_idle_until(None);
    let failed = transcribe_edition(&state, None, &walk_with(&pool, None, None), &later)
        .await
        .expect_err("the model changed");
    assert!(failed.to_string().contains("no whole copy"), "{failed}");
    *model.answers_as.lock().unwrap() = None;

    // A cancelled job stops and keeps its place.
    let queued = library
        .list_jobs(10)
        .await
        .expect("jobs")
        .into_iter()
        .find(|job| job.kind == JobKind::Transcribe && job.payload.title.is_none())
        .expect("the queued walk");
    let job = library
        .claim_job_by_id(&queued.id, queued.lease_generation, "test-owner", 300)
        .await
        .expect("claim")
        .expect("the job is due");
    let ctx = JobExecCtx {
        fence: job.fence().expect("fence"),
        cancel: std::sync::Arc::default(),
        attempt_count: job.attempt_count,
        dedup_key: job.dedup_key,
        lease_expires_at: job.lease_expires_at,
        checkpoint: None,
        invocation_sequence: 1,
        host: None,
        host_bindings: None,
    };
    // Running, it reports its progress and transcribes the book left.
    let summary = walk_transcripts(&state, Some(&ctx), &walk_with(&pool, None, None))
        .await
        .expect("walk");
    assert!(summary.starts_with("1 book(s) transcribed"), "{summary}");
    let cancelled = add_book(&library, storage.path(), "Cancelled", "wav", &audio).await;
    ctx.request_cancel();
    let failed = walk_transcripts(&state, Some(&ctx), &walk_with(&pool, None, None))
        .await
        .expect_err("cancelled");
    assert_eq!(failed.to_string(), "cancelled");
    let failed = transcribe_edition(
        &state,
        Some(&ctx),
        &walk_with(&pool, None, None),
        &cancelled,
    )
    .await
    .expect_err("cancelled");
    assert_eq!(failed.to_string(), "cancelled");
    assert!(library
        .edition_transcript(&cancelled)
        .await
        .expect("read")
        .is_empty());

    // A transcript made again writes over the files of the one before.
    // When a file cannot be written, the earlier rows are forgotten
    // rather than left naming a mixture, and a later walk starts over.
    assert!(!library
        .edition_transcript(&asked)
        .await
        .expect("read")
        .is_empty());
    let sidecar = storage
        .path()
        .join(format!("Asked/Asked.wav{TRANSCRIPT_SUFFIX}"));
    std::fs::remove_file(&sidecar).expect("the earlier file");
    std::fs::create_dir(&sidecar).expect("something in its place");
    let failed = transcribe_edition(&state, None, &walk_with(&pool, None, None), &asked)
        .await
        .expect_err("not stored");
    assert!(failed.to_string().starts_with("no whole copy"), "{failed}");
    assert!(library
        .edition_transcript(&asked)
        .await
        .expect("read")
        .is_empty());
    // The directory in the way would fail every later walk the same way.
    std::fs::remove_dir(&sidecar).expect("cleared");

    // A book another job of this process is transcribing is left to it
    // by a walk; nothing is kept of the lock once both are done.
    let fresh = add_book(&library, storage.path(), "Fresh", "wav", &audio).await;
    let beside = walk_with(&pool, None, None);
    let job = Job {
        library: &library,
        destinations: &destinations,
        pool: beside.pool,
        speech: &speech,
        checkpoints: beside.checkpoints,
        waits: false,
    };
    let lock = writer_lock(&fresh);
    {
        let _held = lock.lock().await;
        let left = job
            .edition(
                &fresh,
                Mode::Sample,
                &mut Pace::new(None, &library, &beside),
            )
            .await
            .expect("run");
        assert!(matches!(left, Heard::Skipped));
    }
    drop_writer_lock(&fresh, lock);
    assert!(WRITERS.lock().unwrap().is_empty());

    // A walk someone asked for starts at the first book wherever the
    // scheduled walk stands, and leaves that walk's place as it was.
    let _ = take_pass();
    let scheduled = Pass {
        stage: Stage::Unheard,
        after: Some("zzzz-past-every-edition".to_owned()),
        changed: false,
        skipped: false,
    };
    keep_pass(scheduled.clone());
    set_idle_until(None);
    let asked_walk = Walk {
        fresh: true,
        ..walk_with(&pool, None, None)
    };
    let summary = walk_transcripts(&state, None, &asked_walk)
        .await
        .expect("walk");
    assert!(summary.ends_with("done"), "{summary}");
    assert!(!library
        .edition_transcript(&fresh)
        .await
        .expect("read")
        .is_empty());
    assert!(!idle());
    assert_eq!(take_pass(), scheduled);
}

#[test]
fn a_node_is_busy_from_a_third_of_its_processors() {
    assert!(!is_busy(None, 4_000));
    assert!(!is_busy(Some(1_399), 4_000));
    assert!(is_busy(Some(1_400), 4_000));
    assert!(is_busy(Some(1), 0));
    // The probe of this machine answers either way without failing.
    let files = tempfile::tempdir().expect("tempdir");
    let _ = system_load(files.path().to_path_buf())();
}

#[test]
fn text_is_kept_as_one_plain_line() {
    assert_eq!(one_line("  It was\n\tday.\u{7} "), "It was day.");
    assert_eq!(one_line(" \u{1} \n"), "");
    let limit = usize::try_from(bookclerk_plugin_abi::MAX_AI_SPEECH_TEXT_BYTES).expect("fits");
    let long = "é ".repeat(limit);
    let line = one_line(&long);
    assert!(line.len() <= limit && line.ends_with('é'));
}

#[test]
fn an_entry_keeps_its_words_inside_the_stretch_and_in_order() {
    let word = |text: &str, start_ms, end_ms| AiSpeechWord {
        text: text.into(),
        start_ms,
        end_ms,
    };
    let long = "x".repeat(200);
    let output = AiSpeechToTextOutput {
        text: "It was day .".into(),
        words: vec![
            word("It", 100, 300),
            word("w as", 250, 200),
            word(" ", 300, 400),
            word(&long, 300, 400),
            word("day.", 90, 5_000),
        ],
        language: None,
        revision: "r1".into(),
        confidence: Some(0),
    };
    let entry = entry(&output, 10_000, 12_000, true).expect("an entry");
    assert_eq!(
        (
            entry.start_ms,
            entry.end_ms,
            entry.text.as_str(),
            entry.confidence
        ),
        (10_000, 12_000, "It was day .", None)
    );
    assert_eq!(
        entry.words,
        vec![
            Word("It".into(), 10_100, 10_300),
            Word("was".into(), 10_250, 10_250),
            Word("day.".into(), 10_250, 12_000),
        ]
    );
    // A model without word times, a stretch of no length and no text
    // give no words and no entry.
    assert!(super::entry(&output, 10_000, 12_000, false)
        .expect("an entry")
        .words
        .is_empty());
    assert!(super::entry(&output, 10_000, 10_000, true).is_none());
    let silent = AiSpeechToTextOutput::default();
    assert!(super::entry(&silent, 0, 1_000, true).is_none());
}

#[test]
fn what_is_heard_of_a_file_stays_in_order() {
    let stretch = |start_ms, end_ms| file::Stretch {
        start_ms,
        end_ms,
        text: "said".into(),
        confidence: None,
        words: vec![Word("said".into(), start_ms, end_ms)],
    };
    let mut heard = FileHeard::default();
    heard.add(vec![stretch(0, 1_000)], None);
    // One that starts inside the last is moved after it, one that ends
    // inside it is left out.
    heard.add(
        vec![stretch(900, 2_000), stretch(500, 1_500)],
        Some("en".into()),
    );
    heard.add(Vec::new(), Some("de".into()));
    assert_eq!(heard.language.as_deref(), Some("en"));
    assert_eq!(
        heard.stretches,
        vec![
            stretch(0, 1_000),
            file::Stretch {
                words: vec![Word("said".into(), 1_000, 2_000)],
                ..stretch(1_000, 2_000)
            },
        ]
    );
}

#[test]
fn spans_that_touch_are_one_covered_span() {
    let span = |file, start_ms, end_ms| FileSpan {
        file,
        window: bookclerk_transcript::plan::Window { start_ms, end_ms },
    };
    let spans = [
        span(0, 0, 1_000),
        span(0, 1_000, 2_000),
        span(1, 0, 500),
        span(0, 5_000, 6_000),
    ];
    assert_eq!(covered(&spans, 0), vec![(0, 2_000), (5_000, 6_000)]);
    assert_eq!(covered(&spans, 1), vec![(0, 500)]);
    assert!(covered(&spans, 2).is_empty());
}

#[tokio::test]
async fn an_unfinished_transcript_is_continued_only_for_the_same_plan() {
    let dir = tempfile::tempdir().expect("tempdir");
    let plan = Plan {
        edition_id: "ed/1".into(),
        destination: "local".into(),
        mode: Mode::Sample,
        model: "@speech/tiny".into(),
        revision: "r1".into(),
        files: vec![PlannedFile {
            key: "A/A.m4b".into(),
            written_at: "2026-01-01T00:00:00Z".into(),
            duration_ms: 60_000,
        }],
    };
    let fresh = load_checkpoint(dir.path(), plan.clone()).await;
    assert_eq!(
        (fresh.spans_done, fresh.resume_ms, fresh.heard.len()),
        (0, None, 1)
    );
    let kept = Checkpoint {
        spans_done: 3,
        resume_ms: Some(1_234),
        ..fresh.clone()
    };
    // The folder is made on the first write, and the name is safe.
    let nested = dir.path().join("transcribe");
    keep_checkpoint(&nested, &kept).await;
    assert_eq!(
        checkpoint_path(&nested, "ed/1")
            .file_name()
            .and_then(|name| name.to_str()),
        Some("ed_1.json")
    );
    assert_eq!(load_checkpoint(&nested, plan.clone()).await, kept);
    // Another model, or a file written again, starts over.
    let other = Plan {
        revision: "r2".into(),
        ..plan.clone()
    };
    assert_eq!(load_checkpoint(&nested, other).await.spans_done, 0);
    std::fs::write(checkpoint_path(&nested, "ed/1"), b"not json").expect("write");
    assert_eq!(load_checkpoint(&nested, plan).await.spans_done, 0);
    // A path that cannot be written only loses the work.
    let blocked = dir.path().join("file");
    std::fs::write(&blocked, b"").expect("write");
    keep_checkpoint(&blocked, &kept).await;

    // Old leftovers go; fresh ones stay.
    let old = nested.join("old.json");
    std::fs::write(&old, b"{}").expect("write");
    let long_ago = std::time::SystemTime::now() - CHECKPOINT_KEEP - Duration::from_secs(60);
    std::fs::File::options()
        .write(true)
        .open(&old)
        .expect("open")
        .set_modified(long_ago)
        .expect("set");
    drop_old_checkpoints(&nested).await;
    assert!(!old.exists());
    assert!(checkpoint_path(&nested, "ed/1").exists());
    drop_old_checkpoints(&dir.path().join("missing")).await;
}
