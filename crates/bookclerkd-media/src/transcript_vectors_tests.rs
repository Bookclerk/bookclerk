//! Tests for the vectors the `transcribe` job makes of stored
//! transcripts.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use async_trait::async_trait;
use bookclerk_integrations::{Integration, IntegrationContext, IntegrationHealth};
use bookclerk_library::{
    section_target, NewCopyTranscript, NewFileTranscript, NewVector, SpokenWords, VectorSpace,
    VECTOR_KIND_SECTION, VECTOR_KIND_TRANSCRIPT,
};
use bookclerk_media::{Confinement, MediaPoolConfig};
use bookclerk_plugin_abi::ai::pack_embedding_vectors;
use bookclerk_plugin_abi::{
    AiModel, AiModelList, AiOutput, AiRunOk, AiTextEmbeddingsOutput, DomainEvent, EventResult,
    PluginError,
};
use bookclerk_transcript::passages::{piece_chars, WINDOW_MS};

use super::tests::{add_book, busy_from, wav, FakeSpeech, PLUGIN, WALKS};
use super::*;

/// A model plugin serving one two-number text embedding model: a text's
/// vector is how many times it says `sea` and how many times `land`,
/// plus a little of both so no text is without direction.
struct FakeEmbed {
    /// The revision it lists and answers with.
    revision: Mutex<String>,
    /// Texts embedded so far.
    texts: AtomicUsize,
    /// Whether a run fails.
    fails: AtomicBool,
    /// Whether a run answers with one vector too few.
    short: AtomicBool,
}

impl FakeEmbed {
    /// A model at revision `r1`.
    fn new() -> Arc<Self> {
        Arc::new(Self {
            revision: Mutex::new("r1".into()),
            texts: AtomicUsize::new(0),
            fails: AtomicBool::new(false),
            short: AtomicBool::new(false),
        })
    }

    /// The space of its vectors now.
    fn space(&self) -> VectorSpace {
        VectorSpace {
            model: "@embedder/tiny".into(),
            revision: self.revision.lock().unwrap().clone(),
            packs: "en".into(),
        }
    }
}

/// The vector [`FakeEmbed`] gives `text`.
fn vector_of(text: &str) -> Vec<f32> {
    let count = |word: &str| {
        f32::from(u16::try_from(text.split_whitespace().filter(|w| *w == word).count()).unwrap())
    };
    vec![count("sea") + 0.01, count("land") + 0.01]
}

#[async_trait]
impl Integration for FakeEmbed {
    fn id(&self) -> &str {
        "embedder"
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
            id: "embedder".into(),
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
                task: AiTask::TextEmbeddings,
                revision: self.revision.lock().unwrap().clone(),
                dimensions: Some(2),
                max_tokens: Some(512),
                languages: vec!["en".into()],
                max_audio_ms: None,
                word_times: false,
            }],
        })
    }

    async fn ai_run(&self, params: AiRunParams) -> Result<AiRunOk, PluginError> {
        if self.fails.load(Ordering::SeqCst) {
            return Err(PluginError::internal("the model is out"));
        }
        let texts = &params.input.text_embeddings.texts;
        self.texts.fetch_add(texts.len(), Ordering::SeqCst);
        let mut vectors: Vec<Vec<f32>> = texts.iter().map(|text| vector_of(&text.text)).collect();
        if self.short.load(Ordering::SeqCst) {
            vectors.pop();
        }
        Ok(AiRunOk {
            output: AiOutput {
                text_embeddings: AiTextEmbeddingsOutput {
                    dimensions: 2,
                    vectors: pack_embedding_vectors(&vectors),
                    revision: self.revision.lock().unwrap().clone(),
                    fallbacks: Vec::new(),
                },
                speech_to_text: Default::default(),
            },
            model: None,
        })
    }
}

/// A transcript of a file `duration_ms` long that was listened to whole,
/// with a stretch of `text` at each `(start, text)`.
fn said(duration_ms: u64, stretches: &[(u64, &str)]) -> Transcript {
    Transcript {
        header: file::Header {
            transcript: file::FORMAT,
            model: "@speech/tiny".into(),
            revision: "r1".into(),
            mode: Mode::Full,
            duration_ms,
            language: Some("en".into()),
            word_times: false,
            covered: vec![(0, duration_ms)],
        },
        stretches: stretches
            .iter()
            .map(|(start, text)| file::Stretch {
                start_ms: *start,
                end_ms: start + 1_000,
                text: (*text).to_owned(),
                confidence: None,
                words: Vec::new(),
            })
            .collect(),
    }
}

/// Stores `transcript` as [`store_uncounted`] does, with its words, so a
/// walk has only its vectors to make.
async fn store_transcript(
    library: &LibraryStore,
    storage: &Path,
    edition: &str,
    title: &str,
    transcript: &Transcript,
) {
    store_uncounted(library, storage, edition, title, transcript).await;
    let write_id = library.edition_transcript(edition).await.expect("read")[0]
        .write_id
        .clone();
    assert!(library
        .store_transcript_words(edition, &write_id, &SpokenWords::of([transcript]))
        .await
        .expect("store"));
}

/// Stores `transcript` as the transcript of the one audio file of
/// `edition` (a book of [`add_book`] called `title`).
async fn store_uncounted(
    library: &LibraryStore,
    storage: &Path,
    edition: &str,
    title: &str,
    transcript: &Transcript,
) {
    let (key, written_at) = library
        .edition_audio_stamps(edition, "local")
        .await
        .expect("read")
        .pop()
        .expect("the audio file");
    assert_eq!(key, format!("{title}/{title}.wav"));
    let transcript_key = format!("{key}{TRANSCRIPT_SUFFIX}");
    std::fs::write(
        storage.join(&transcript_key),
        transcript.to_bytes().expect("a transcript"),
    )
    .expect("write");
    assert!(library
        .record_edition_file(
            "local",
            &transcript_key,
            &FileOwner::Edition(edition.to_owned()),
            FileRole::Transcript,
        )
        .await
        .expect("record"));
    assert!(library
        .store_copy_transcript(&NewCopyTranscript {
            edition_id: edition,
            mode: transcript.header.mode,
            readable: true,
            model: "@speech/tiny",
            revision: "r1",
            files: &[NewFileTranscript {
                destination: "local".into(),
                storage_key: key,
                written_at,
                transcript_key,
                offset_ms: 0,
                duration_ms: transcript.header.duration_ms,
                covered_ms: transcript.covered_ms(),
                words: transcript.word_count(),
            }],
        })
        .await
        .expect("store"));
}

/// The stored vector of `target` of `kind` in `space` with its stamp.
async fn vector(
    library: &LibraryStore,
    kind: &str,
    space: &VectorSpace,
    target: &str,
) -> Option<(Vec<f32>, String)> {
    library
        .stamped_vectors(kind, space, &[target.to_owned()])
        .await
        .expect("read")
        .remove(target)
        .map(|stored| {
            (
                bookclerk_discover::bytes_to_vector(&stored.vector),
                stored.stamp,
            )
        })
}

/// Whether `a` and `b` are the same vector, give or take rounding.
fn close(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5)
}

/// `vector` at length 1.
fn unit(vector: &[f32]) -> Vec<f32> {
    let length = vector.iter().map(|x| x * x).sum::<f32>().sqrt();
    vector.iter().map(|x| x / length).collect()
}

/// The editions on `local` whose transcript has no vectors in `space`.
async fn unembedded(library: &LibraryStore, space: &VectorSpace) -> Vec<String> {
    library
        .transcripts_without_vectors(&["local".to_string()], space, None, 100)
        .await
        .expect("read")
}

/// A node with a text-embedding model and no speech model embeds the
/// transcripts that stand: a vector for each window and one for the
/// book, again when the transcript or the model changes.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::too_many_lines)]
async fn the_walk_embeds_stored_transcripts() {
    let _walks = WALKS.lock().await;
    set_idle_until(None);
    keep_pass(Pass::default());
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
    let sea = add_book(&library, storage.path(), "Sea", "wav", &audio).await;
    let pool = bookclerk_codecs::in_process_pool();
    let walk_with = |slice, load: Option<LoadProbe>| Walk {
        pool: &pool,
        checkpoints: scratch.path(),
        settle: Duration::ZERO,
        slice,
        load,
        load_every: Duration::ZERO,
        fresh: false,
    };
    let admitted = || async {
        let key =
            JobKind::Transcribe.dedup_key(&job_payload("node-a", None, JobTrigger::Scheduler));
        library
            .job_admitted_since(&key, Utc::now() - chrono::Duration::minutes(1))
            .await
            .expect("read")
    };
    // Two windows and a short end that joins the second; the second
    // window's text is long enough for two pieces.
    let long = "land ".repeat(250);
    let heard = said(
        2 * WINDOW_MS + 10_000,
        &[
            (0, "the sea the sea"),
            (60_000, "sea again"),
            (WINDOW_MS, long.trim()),
            (WINDOW_MS + 30_000, long.trim()),
            (2 * WINDOW_MS + 5_000, "sea at last"),
        ],
    );
    store_transcript(&library, storage.path(), &sea, "Sea", &heard).await;

    let model = FakeEmbed::new();
    let space = model.space();
    // With no model of either kind nothing is queued. The beat still
    // removes the vectors of a transcript that is gone, once an hour.
    let leave = |target: &'static str| {
        let library = library.clone();
        let space = space.clone();
        async move {
            library
                .put_vectors(
                    VECTOR_KIND_TRANSCRIPT,
                    &space,
                    2,
                    &[NewVector {
                        target_id: target,
                        vector: &[0; 8],
                        text_hash: "a write that is gone",
                    }],
                )
                .await
                .expect("store");
        }
    };
    leave("gone").await;
    set_pruned_at(None);
    queue_transcribe_settled(&state, "node-a", false, Duration::ZERO).await;
    assert!(!admitted().await);
    assert!(vector(&library, VECTOR_KIND_TRANSCRIPT, &space, "gone")
        .await
        .is_none());
    leave("gone-later").await;
    queue_transcribe_settled(&state, "node-a", false, Duration::ZERO).await;
    assert!(
        vector(&library, VECTOR_KIND_TRANSCRIPT, &space, "gone-later")
            .await
            .is_some()
    );
    set_pruned_at(None);
    queue_transcribe_settled(&state, "node-a", false, Duration::ZERO).await;
    assert!(
        vector(&library, VECTOR_KIND_TRANSCRIPT, &space, "gone-later")
            .await
            .is_none()
    );
    state
        .integrations
        .write()
        .await
        .register(Arc::clone(&model) as Arc<dyn Integration>);
    assert_eq!(unembedded(&library, &space).await, vec![sea.clone()]);

    // A slice that is over, a busy node and a model that fails leave the
    // transcript for later.
    let summary = walk_transcripts(&state, None, &walk_with(Some(Duration::ZERO), None))
        .await
        .expect("walk");
    assert!(summary.ends_with("; more remain"), "{summary}");
    let summary = walk_transcripts(&state, None, &walk_with(None, Some(busy_from(1))))
        .await
        .expect("walk");
    assert!(
        summary.ends_with("the node is busy; more remain"),
        "{summary}"
    );
    assert_eq!(model.texts.load(Ordering::SeqCst), 0);
    for broken in [&model.fails, &model.short] {
        broken.store(true, Ordering::SeqCst);
        let summary = walk_transcripts(&state, None, &walk_with(None, None))
            .await
            .expect("walk");
        assert_eq!(
            summary,
            "0 book(s) transcribed, 0 could not be decoded, 1 left for later, 0 changed; done"
        );
        // A pass that changed nothing holds off the next.
        assert!(idle());
        set_idle_until(None);
        broken.store(false, Ordering::SeqCst);
    }
    assert!(vector(&library, VECTOR_KIND_TRANSCRIPT, &space, &sea)
        .await
        .is_none());

    // The heartbeat queues the walk for the transcript alone, and the
    // walk stores its vectors.
    queue_transcribe_settled(&state, "node-a", false, Duration::ZERO).await;
    assert!(admitted().await);
    let summary = walk_transcripts(&state, None, &walk_with(None, None))
        .await
        .expect("walk");
    assert_eq!(
        summary,
        "0 book(s) transcribed, 0 could not be decoded, 0 left for later, 0 changed, \
         1 embedded; done"
    );
    assert!(!idle());
    assert!(unembedded(&library, &space).await.is_empty());
    let write_id = library.edition_transcript(&sea).await.expect("read")[0]
        .write_id
        .clone();
    let first = unit(&vector_of("the sea the sea sea again"));
    let (stored, stamp) = vector(
        &library,
        VECTOR_KIND_SECTION,
        &space,
        &section_target(&sea, &write_id, 0),
    )
    .await
    .expect("the first window");
    assert!(close(&stored, &first), "{stored:?}");
    assert_eq!(stamp, write_id);
    // The second window is its pieces' vectors, each at length 1, as
    // one: the long text twice, the second time with the end.
    let pieces = [
        unit(&vector_of(long.trim())),
        unit(&vector_of(&format!("{} sea at last", long.trim()))),
    ];
    let second = unit(&[pieces[0][0] + pieces[1][0], pieces[0][1] + pieces[1][1]]);
    let (stored, _) = vector(
        &library,
        VECTOR_KIND_SECTION,
        &space,
        &section_target(&sea, &write_id, WINDOW_MS),
    )
    .await
    .expect("the second window");
    assert!(close(&stored, &second), "{stored:?}");
    assert!(vector(
        &library,
        VECTOR_KIND_SECTION,
        &space,
        &section_target(&sea, &write_id, 2 * WINDOW_MS)
    )
    .await
    .is_none());
    // The book's vector counts both windows the same.
    let (stored, stamp) = vector(&library, VECTOR_KIND_TRANSCRIPT, &space, &sea)
        .await
        .expect("the book");
    assert!(close(
        &stored,
        &unit(&[first[0] + second[0], first[1] + second[1]])
    ));
    assert_eq!(stamp, write_id);
    // Three pieces, read once by the run that answered short and once
    // now.
    assert_eq!(model.texts.load(Ordering::SeqCst), 6);

    // Nothing is left to do: the next walk runs no model.
    let summary = walk_transcripts(&state, None, &walk_with(None, None))
        .await
        .expect("walk");
    assert!(summary.ends_with("0 changed; done"), "{summary}");
    assert_eq!(model.texts.load(Ordering::SeqCst), 6);

    // A transcript made again is embedded again, and the vectors of the
    // one before it go.
    let again = said(WINDOW_MS, &[(0, "land ahead")]);
    store_transcript(&library, storage.path(), &sea, "Sea", &again).await;
    assert_eq!(unembedded(&library, &space).await, vec![sea.clone()]);
    let asked = Walk {
        fresh: true,
        ..walk_with(None, None)
    };
    let summary = walk_transcripts(&state, None, &asked).await.expect("walk");
    assert!(summary.ends_with("1 embedded; done"), "{summary}");
    let (stored, stamp) = vector(&library, VECTOR_KIND_TRANSCRIPT, &space, &sea)
        .await
        .expect("the book");
    assert!(close(&stored, &unit(&vector_of("land ahead"))));
    assert_ne!(stamp, write_id);
    assert!(vector(
        &library,
        VECTOR_KIND_SECTION,
        &space,
        &section_target(&sea, &write_id, WINDOW_MS)
    )
    .await
    .is_none());

    // A model at another revision makes another space, and the
    // transcript is embedded there too.
    *model.revision.lock().unwrap() = "r2".into();
    state.deployment_runtime().ai.forget_listings().await;
    let next = model.space();
    assert_eq!(unembedded(&library, &next).await, vec![sea.clone()]);
    let summary = walk_transcripts(&state, None, &asked).await.expect("walk");
    assert!(summary.ends_with("1 embedded; done"), "{summary}");
    assert!(vector(&library, VECTOR_KIND_TRANSCRIPT, &next, &sea)
        .await
        .is_some());

    // A long transcript is embedded a run of the model at a time, each
    // run's windows stored as they are made: a walk that gives way in
    // the middle leaves the rest, and the next makes only those.
    let long_book = add_book(&library, storage.path(), "Long", "wav", &audio).await;
    let stretches: Vec<(u64, &str)> = (0..20).map(|n| (n * WINDOW_MS, "sea land")).collect();
    let whole = said(20 * WINDOW_MS, &stretches);
    store_transcript(&library, storage.path(), &long_book, "Long", &whole).await;
    let before = model.texts.load(Ordering::SeqCst);
    let summary = walk_transcripts(&state, None, &walk_with(None, Some(busy_from(2))))
        .await
        .expect("walk");
    assert!(
        summary.ends_with("the node is busy; more remain"),
        "{summary}"
    );
    assert_eq!(model.texts.load(Ordering::SeqCst) - before, 16);
    assert!(vector(&library, VECTOR_KIND_TRANSCRIPT, &next, &long_book)
        .await
        .is_none());
    let summary = walk_transcripts(&state, None, &walk_with(Some(Duration::ZERO), None))
        .await
        .expect("walk");
    assert!(summary.ends_with("; more remain"), "{summary}");
    let summary = walk_transcripts(&state, None, &walk_with(None, None))
        .await
        .expect("walk");
    assert!(summary.ends_with("1 embedded; done"), "{summary}");
    assert_eq!(model.texts.load(Ordering::SeqCst) - before, 20);
    let (stored, _) = vector(&library, VECTOR_KIND_TRANSCRIPT, &next, &long_book)
        .await
        .expect("the book");
    assert!(close(&stored, &unit(&vector_of("sea land"))));

    // A transcript file that is gone, or is no transcript, is left for a
    // later walk.
    let land = add_book(&library, storage.path(), "Land", "wav", &audio).await;
    store_transcript(&library, storage.path(), &land, "Land", &again).await;
    let sidecar = storage
        .path()
        .join(format!("Land/Land.wav{TRANSCRIPT_SUFFIX}"));
    for broken in [None, Some(b"not a transcript".as_slice())] {
        match broken {
            None => std::fs::remove_file(&sidecar).expect("remove"),
            Some(bytes) => std::fs::write(&sidecar, bytes).expect("write"),
        }
        let summary = walk_transcripts(&state, None, &asked).await.expect("walk");
        assert!(summary.contains("1 left for later"), "{summary}");
    }
    assert_eq!(unembedded(&library, &next).await, vec![land.clone()]);

    // Asked about on its own: an edition with no transcript, one in
    // which nothing was said, a node without the destination, and a
    // cancelled job.
    let destinations = owner_destinations(&state).await.expect("destinations");
    let router = Arc::clone(&state.deployment_runtime().ai);
    let mut embedder = ModelEmbedder::current(&router).await.expect("the model");
    let mut pace = Pace::new(None, &library, &asked);
    let chars = piece_chars(embedder.max_tokens());
    assert_eq!(chars, 1536);
    assert_eq!(
        embed_edition(
            &library,
            &destinations,
            &mut embedder,
            chars,
            "no-such",
            &mut pace
        )
        .await
        .expect("read"),
        Embedded::Gone
    );
    let silent = add_book(&library, storage.path(), "Silent", "wav", &audio).await;
    let (key, written_at) = library
        .edition_audio_stamps(&silent, "local")
        .await
        .expect("read")
        .pop()
        .expect("the audio file");
    assert!(library
        .store_copy_transcript(&NewCopyTranscript {
            edition_id: &silent,
            mode: Mode::Sample,
            readable: true,
            model: "@speech/tiny",
            revision: "r1",
            files: &[NewFileTranscript {
                destination: "local".into(),
                storage_key: key,
                written_at,
                transcript_key: String::new(),
                offset_ms: 0,
                duration_ms: 90_000,
                covered_ms: 90_000,
                words: 0,
            }],
        })
        .await
        .expect("store"));
    assert_eq!(
        embed_edition(
            &library,
            &destinations,
            &mut embedder,
            chars,
            &silent,
            &mut pace
        )
        .await
        .expect("read"),
        Embedded::Skipped
    );
    assert_eq!(
        embed_edition(&library, &[], &mut embedder, chars, &sea, &mut pace)
            .await
            .expect("read"),
        Embedded::Skipped
    );

    // A cancelled job stops the walk before the next transcript, and in
    // the middle of one.
    enqueue_transcribe(&state, "node-a", None, JobTrigger::Scheduler)
        .await
        .expect("admit");
    let queued = library
        .list_jobs(10)
        .await
        .expect("jobs")
        .into_iter()
        .find(|job| job.kind == JobKind::Transcribe)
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
    ctx.request_cancel();
    let failed = walk_transcripts(&state, Some(&ctx), &asked)
        .await
        .expect_err("cancelled");
    assert_eq!(failed.to_string(), "cancelled");
    std::fs::write(&sidecar, again.to_bytes().expect("a transcript")).expect("write");
    let mut pace = Pace::new(Some(&ctx), &library, &asked);
    assert_eq!(
        embed_edition(
            &library,
            &destinations,
            &mut embedder,
            chars,
            &land,
            &mut pace
        )
        .await
        .expect("read"),
        Embedded::Paused(Stop::Cancelled)
    );
    // Nor are its words read and counted for a cancelled job.
    assert_eq!(
        count_words(&library, &destinations, &land, &mut pace)
            .await
            .expect("read"),
        Counted::Cancelled
    );
    set_idle_until(None);
    keep_pass(Pass::default());
}

/// The book vector of `edition`'s transcript in `space`.
async fn said_vector(library: &LibraryStore, space: &VectorSpace, edition: &str) -> Vec<f32> {
    vector(library, VECTOR_KIND_TRANSCRIPT, space, edition)
        .await
        .expect("the book")
        .0
}

/// The stored words of `edition`.
async fn words_of(library: &LibraryStore, edition: &str) -> Option<SpokenWords> {
    library
        .transcript_words(&[edition.to_owned()])
        .await
        .expect("read")
        .remove(edition)
}

/// A node with no model at all still counts the words of the transcripts
/// it holds, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_walk_counts_the_words_of_stored_transcripts() {
    let _walks = WALKS.lock().await;
    set_idle_until(None);
    keep_pass(Pass::default());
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
    let sea = add_book(&library, storage.path(), "Sea", "wav", &audio).await;
    let land = add_book(&library, storage.path(), "Land", "wav", &audio).await;
    let heard = said(10_000, &[(0, "The sea, the sea!"), (5_000, "and the land")]);
    store_uncounted(&library, storage.path(), &sea, "Sea", &heard).await;
    let pool = bookclerk_codecs::in_process_pool();
    let walk_with = |slice, load: Option<LoadProbe>| Walk {
        pool: &pool,
        checkpoints: scratch.path(),
        settle: Duration::ZERO,
        slice,
        load,
        load_every: Duration::ZERO,
        fresh: false,
    };

    // The heartbeat queues the walk for the words alone.
    queue_transcribe_settled(&state, "node-a", false, Duration::ZERO).await;
    let key = JobKind::Transcribe.dedup_key(&job_payload("node-a", None, JobTrigger::Scheduler));
    assert!(library
        .job_admitted_since(&key, Utc::now() - chrono::Duration::minutes(1))
        .await
        .expect("read"));

    // A slice that is over and a busy node leave them for later.
    for (walk, ending) in [
        (walk_with(Some(Duration::ZERO), None), "; more remain"),
        (
            walk_with(None, Some(busy_from(1))),
            "the node is busy; more remain",
        ),
    ] {
        let summary = walk_transcripts(&state, None, &walk).await.expect("walk");
        assert!(summary.ends_with(ending), "{summary}");
        assert_eq!(words_of(&library, &sea).await, None);
    }
    let summary = walk_transcripts(&state, None, &walk_with(None, None))
        .await
        .expect("walk");
    assert_eq!(
        summary,
        "0 book(s) transcribed, 0 could not be decoded, 0 left for later, 0 changed, \
         1 indexed; no speech-to-text model"
    );
    // A model deployed next is asked at the next beat.
    assert!(!idle());
    let mut words = SpokenWords::default();
    words.add_text("the sea the sea and the land");
    assert_eq!(words_of(&library, &sea).await, Some(words));

    // A transcript whose file is gone is left, and holds off the next
    // walk.
    store_uncounted(&library, storage.path(), &land, "Land", &heard).await;
    let file = storage
        .path()
        .join(format!("Land/Land.wav{TRANSCRIPT_SUFFIX}"));
    std::fs::remove_file(file).expect("remove");
    let summary = walk_transcripts(&state, None, &walk_with(None, None))
        .await
        .expect("walk");
    assert!(summary.contains("1 left for later"), "{summary}");
    assert!(idle());
    assert_eq!(words_of(&library, &land).await, None);
    let walk = walk_with(None, None);
    let mut pace = Pace::new(None, &library, &walk);
    assert_eq!(
        count_words(&library, &[], &land, &mut pace)
            .await
            .expect("read"),
        Counted::Skipped
    );
    assert_eq!(
        count_words(&library, &[], "no such edition", &mut pace)
            .await
            .expect("read"),
        Counted::Gone
    );
    set_idle_until(None);
    keep_pass(Pass::default());
}

/// With both models on the node a book's transcript is embedded as soon
/// as it is stored, by the walk and by a job for one edition.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_transcript_is_embedded_at_once() {
    let _walks = WALKS.lock().await;
    set_idle_until(None);
    keep_pass(Pass::default());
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
    let files = tempfile::tempdir().expect("tempdir");
    let storage = tempfile::tempdir().expect("tempdir");
    let scratch = tempfile::tempdir().expect("tempdir");
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    crate::node_api::uploads::set_test_destination(files.path(), storage.path());
    library
        .upsert_account(PLUGIN, "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let book = add_book(&library, storage.path(), "Both", "wav", &wav()).await;
    let speech = FakeSpeech::new();
    let model = FakeEmbed::new();
    let space = model.space();
    {
        let mut integrations = state.integrations.write().await;
        integrations.register(speech as Arc<dyn Integration>);
        integrations.register(Arc::clone(&model) as Arc<dyn Integration>);
    }
    let walk = Walk {
        pool: &pool,
        checkpoints: scratch.path(),
        settle: Duration::ZERO,
        slice: None,
        load: None,
        load_every: Duration::ZERO,
        fresh: true,
    };
    let summary = walk_transcripts(&state, None, &walk).await.expect("walk");
    assert_eq!(
        summary,
        "1 book(s) transcribed, 0 could not be decoded, 0 left for later, 0 changed, \
         1 embedded; done"
    );
    let write_id = library.edition_transcript(&book).await.expect("read")[0]
        .write_id
        .clone();
    let (_, stamp) = vector(&library, VECTOR_KIND_TRANSCRIPT, &space, &book)
        .await
        .expect("the book");
    assert_eq!(stamp, write_id);
    assert!(vector(
        &library,
        VECTOR_KIND_SECTION,
        &space,
        &section_target(&book, &write_id, 0)
    )
    .await
    .is_some());

    let words = words_of(&library, &book).await.expect("the words");
    assert!(!words.is_empty());

    // The node's index of works reads the transcript's vector beside the
    // work's own once there is one, and drops it with the transcript.
    let work = library
        .work_of_edition(&book)
        .await
        .expect("read")
        .expect("the work");
    let mut own = said_vector(&library, &space, &book).await;
    own.reverse();
    library
        .put_vectors(
            bookclerk_library::VECTOR_KIND_WORK,
            &space,
            2,
            &[NewVector {
                target_id: &work,
                vector: &bookclerk_discover::vector_to_bytes(&own),
                text_hash: "h",
            }],
        )
        .await
        .expect("store");
    let index = &state.work_vectors;
    let heard = index.current(&library, &space).await.expect("read");
    assert_eq!(heard.heard_works(), 1);
    library
        .put_vectors(
            VECTOR_KIND_TRANSCRIPT,
            &space,
            2,
            &[NewVector {
                target_id: &book,
                vector: &bookclerk_discover::vector_to_bytes(&own),
                text_hash: &write_id,
            }],
        )
        .await
        .expect("store");
    index.changed().await;
    let changed = index.current(&library, &space).await.expect("read");
    assert_eq!(changed.heard_works(), 1);
    assert!(!Arc::ptr_eq(&changed, &heard));
    library.forget_copy_transcript(&book).await.expect("forget");
    index.changed().await;
    let unheard = index.current(&library, &space).await.expect("read");
    assert_eq!(unheard.heard_works(), 0);
    assert_eq!(unheard.generation(), heard.generation());

    // A job for the edition replaces the transcript, its words and its
    // vectors.
    let summary = transcribe_edition(&state, None, &walk, &book)
        .await
        .expect("run");
    assert_eq!(summary, "transcribed (sample)");
    let (_, stamp) = vector(&library, VECTOR_KIND_TRANSCRIPT, &space, &book)
        .await
        .expect("the book");
    assert_ne!(stamp, write_id);
    assert!(unembedded(&library, &space).await.is_empty());
    // The fake model never says the same word twice.
    let again = words_of(&library, &book).await.expect("the words");
    assert!(!again.is_empty() && again != words);

    // A model that fails leaves the new transcript for the walk.
    model.fails.store(true, Ordering::SeqCst);
    let summary = transcribe_edition(&state, None, &walk, &book)
        .await
        .expect("run");
    assert_eq!(summary, "transcribed (sample)");
    assert_eq!(unembedded(&library, &space).await, vec![book.clone()]);

    // A node that cannot decode audio still embeds the transcripts that
    // stand, and holds off the next walk as it does with nothing to
    // embed.
    model.fails.store(false, Ordering::SeqCst);
    add_book(&library, storage.path(), "Unheard", "wav", &wav()).await;
    let no_worker = bookclerk_codecs::in_process_pool();
    let summary = walk_transcripts(
        &state,
        None,
        &Walk {
            pool: &no_worker,
            fresh: false,
            ..walk
        },
    )
    .await
    .expect("walk");
    assert_eq!(
        summary,
        "0 book(s) transcribed, 0 could not be decoded, 0 left for later, 0 changed, \
         1 embedded; no confined media worker"
    );
    assert!(unembedded(&library, &space).await.is_empty());
    assert!(idle());
    assert_eq!(take_pass(), Pass::default());
    set_idle_until(None);
    keep_pass(Pass::default());
}

/// A file listened to whole with nothing said counts as listened to; one
/// heard in part, one that could not be decoded and one with a
/// transcript file do not add a span.
#[test]
fn a_silent_file_heard_whole_is_a_listened_span() {
    let row =
        |offset_ms, covered_ms, key: Option<&str>, readable| bookclerk_library::FileTranscript {
            destination: "local".to_owned(),
            storage_key: "a.wav".to_owned(),
            transcript_key: key.map(str::to_owned),
            mode: Mode::Full,
            readable,
            model: "@transcriber/m".to_owned(),
            revision: "r1".to_owned(),
            offset_ms,
            duration_ms: 60_000,
            covered_ms,
            words: 0,
            write_id: "w".to_owned(),
            computed_at: "2026-01-01T00:00:00Z".to_owned(),
        };
    let rows = [
        row(0, 60_000, None, true),
        row(60_000, 60_000, Some("b.wav.transcript.jsonl"), true),
        row(120_000, 30_000, None, true),
        row(180_000, 0, None, false),
        row(240_000, 60_000, None, true),
    ];
    assert_eq!(
        crate::transcript_vectors::silent_spans(&rows),
        vec![(0, 60_000), (240_000, 300_000)]
    );
}
