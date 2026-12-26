//! Tests for the `file_fingerprint` walk.

use bookclerk_library::{FileOwner, FilePrintState, FileProbe, FileRole, NewBook};
use bookclerk_media::{Confinement, MediaPoolConfig};

use super::*;

/// The storefront's provenance-qualified key, as listings record it.
const PLUGIN: &str = "platform:bookclerk/audible";

/// Thirty seconds of 8 kHz mono WAV: a rising tone, so every stretch of it
/// hashes differently.
fn wav() -> Vec<u8> {
    let frames = 240_000_u32;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + frames * 2).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    for value in [16_u32, 0x0001_0001, 8_000, 16_000, 0x0010_0002] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(frames * 2).to_le_bytes());
    let mut phase = 0.0_f64;
    for frame in 0..frames {
        let hz = 200.0 + f64::from(frame) / 200.0;
        phase += hz * std::f64::consts::TAU / 8_000.0;
        #[allow(clippy::cast_possible_truncation)]
        let sample = (phase.sin() * 8_000.0) as i16;
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// The walk fingerprints probed audio through the media worker, records
/// audio that cannot be decoded, reads nothing without a worker, and the
/// heartbeat queues it only while there is something to do.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_walk_fingerprints_probed_audio() {
    let files = tempfile::tempdir().expect("tempdir");
    let storage = tempfile::tempdir().expect("tempdir");
    let (state, library) = crate::node_api::tests::test_state(&files).await;
    crate::node_api::uploads::set_test_destination(files.path(), storage.path());
    library
        .upsert_account(PLUGIN, "acct", "us", None, true, "audible")
        .await
        .expect("account");
    let book = library
        .upsert_book(&NewBook {
            plugin_key: PLUGIN.to_string(),
            ..NewBook::minimal("B0PRINT1", "acct", "us", "Heard")
        })
        .await
        .expect("book");
    let edition = library
        .edition_of_holding(&book.holding_id)
        .await
        .expect("read")
        .expect("edition");
    let owner = FileOwner::Edition(edition);
    std::fs::create_dir_all(storage.path().join("Heard")).expect("dir");
    std::fs::write(storage.path().join("Heard/Heard.wav"), wav()).expect("write");
    std::fs::write(storage.path().join("Heard/part 2.mp3"), vec![9_u8; 2048]).expect("write");
    for (key, role) in [
        ("Heard/Heard.wav", FileRole::Audio),
        ("Heard/part 2.mp3", FileRole::Part),
    ] {
        assert!(library
            .record_edition_file("local", key, &owner, role)
            .await
            .expect("record"));
    }
    let local = ["local".to_string()];
    let unprinted = || async {
        library
            .unprinted_audio_files(&local, ALGORITHM, "9999-01-01T00:00:00Z", None, 10)
            .await
            .expect("read")
    };
    let admitted = || async {
        let key = JobKind::FileFingerprint.dedup_key(&walk_payload("node-a"));
        library
            .job_admitted_since(&key, Utc::now() - chrono::Duration::minutes(1))
            .await
            .expect("read")
    };

    // A file that has not been probed is not known to be audio yet.
    assert!(unprinted().await.is_empty());
    queue_file_fingerprint_settled(&state, "node-a", Duration::ZERO).await;
    assert!(!admitted().await);
    let probe = FileProbe {
        content_type: "audio/wav".to_string(),
        bitrate_kbps: Some(128),
        lossless: true,
        source_store: None,
    };
    for file in library
        .unprobed_audio_files(&local, "9999-01-01T00:00:00Z", None, 10)
        .await
        .expect("read")
    {
        assert!(library
            .set_backfilled_file_probe(&file, &probe, &[])
            .await
            .expect("probe"));
    }
    assert_eq!(unprinted().await.len(), 2);

    // Rows written just now are still settling.
    queue_file_fingerprint_if_due(&state, "node-a").await;
    assert!(!admitted().await);

    // Without a media worker nothing is decoded here, and the node holds
    // off the next walk.
    let no_worker = bookclerk_codecs::in_process_pool();
    let summary = walk_file_fingerprints(&state, None, &no_worker, Duration::ZERO, SLICE)
        .await
        .expect("walk");
    assert!(summary.ends_with("no confined media worker"), "{summary}");
    assert_eq!(unprinted().await.len(), 2);
    assert!(idle());
    queue_file_fingerprint_settled(&state, "node-a", Duration::ZERO).await;
    assert!(!admitted().await);
    set_idle_until(None);

    // With the setting off the heartbeat queues nothing.
    state.config.write().await.media.fingerprints = false;
    queue_file_fingerprint_settled(&state, "node-a", Duration::ZERO).await;
    assert!(!admitted().await);
    // A walk queued before the setting was turned off does nothing either.
    assert_eq!(
        run_file_fingerprint(&state, None).await.expect("run"),
        "fingerprints are turned off"
    );
    state.config.write().await.media.fingerprints = true;

    // Otherwise it queues one walk, which absorbs another.
    queue_file_fingerprint_settled(&state, "node-a", Duration::ZERO).await;
    assert!(admitted().await);
    let AdmitJob::Duplicate(_) = enqueue_file_fingerprint(&state, "node-a")
        .await
        .expect("admit")
    else {
        panic!("the queued walk absorbs another");
    };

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

    // A slice that is already over reads nothing and leaves the rest.
    let summary = walk_file_fingerprints(&state, None, &pool, Duration::ZERO, Duration::ZERO)
        .await
        .expect("walk");
    assert!(
        summary.starts_with("0 file(s) fingerprinted") && summary.ends_with("more remain"),
        "{summary}"
    );
    assert!(!idle(), "a slice that ran out of time is continued");

    // A file whose read stalls, or takes too long, is left for later.
    let destinations = owner_destinations(&state).await.expect("destinations");
    let heard = unprinted()
        .await
        .into_iter()
        .find(|file| file.storage_key == "Heard/Heard.wav")
        .expect("unprinted");
    for (chunk, file) in [
        (Duration::ZERO, FILE_TIMEOUT),
        (CHUNK_TIMEOUT, Duration::ZERO),
    ] {
        let limits = Limits {
            ctx: None,
            library: &library,
            chunk,
            file,
        };
        let printed = print_one(&pool, &library, &destinations[0], &heard, &limits)
            .await
            .expect("print");
        assert_eq!(printed, Printed::Skipped);
    }
    assert_eq!(unprinted().await.len(), 2);

    // A cancelled job stops at the file it is reading, stores nothing and
    // keeps its place.
    let queued = library
        .list_jobs(10)
        .await
        .expect("jobs")
        .into_iter()
        .find(|job| job.kind == JobKind::FileFingerprint)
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
    let limits = Limits {
        ctx: Some(&ctx),
        library: &library,
        chunk: CHUNK_TIMEOUT,
        file: FILE_TIMEOUT,
    };
    let printed = print_one(&pool, &library, &destinations[0], &heard, &limits)
        .await
        .expect("print");
    assert_eq!(printed, Printed::Cancelled);
    assert_eq!(unprinted().await.len(), 2);

    // A slice continues after the last file the one before handled, and a
    // pass that reaches the end starts the next from the first file.
    keep_pass(Pass {
        after: Some(("local".to_owned(), "Heard/Heard.wav".to_owned())),
        ..Pass::default()
    });
    let summary = walk_file_fingerprints(&state, None, &pool, Duration::ZERO, SLICE)
        .await
        .expect("walk");
    assert!(
        summary.starts_with("0 file(s) fingerprinted, 1 could not be decoded")
            && summary.ends_with("done"),
        "{summary}"
    );
    assert_eq!(take_pass(), Pass::default());

    let summary = walk_file_fingerprints(&state, None, &pool, Duration::ZERO, SLICE)
        .await
        .expect("walk");
    assert!(
        summary.starts_with("1 file(s) fingerprinted, 0 could not be decoded, 0 left"),
        "{summary}"
    );
    assert!(summary.ends_with("done"), "{summary}");
    assert!(
        !idle(),
        "a walk that stored prints does not hold off the next"
    );
    let FilePrintState::Stored(print) = library
        .file_fingerprint("local", "Heard/Heard.wav")
        .await
        .expect("read")
    else {
        panic!("the audio has a print");
    };
    assert_eq!(print.algorithm, ALGORITHM);
    // About eight hashes a second.
    assert!((215..=243).contains(&print.hashes), "{}", print.hashes);
    assert!(
        (29_900..=30_100).contains(&print.duration_ms),
        "{}",
        print.duration_ms
    );
    let hashes =
        bookclerk_fingerprint::Print::from_segments(print.segments.iter().map(Vec::as_slice))
            .expect("decodes");
    assert_eq!(
        u64::try_from(hashes.hashes().len()).expect("fits"),
        print.hashes
    );
    assert_eq!(hex::encode(hashes.digest()), print.digest);
    assert!(matches!(
        library
            .file_fingerprint("local", "Heard/part 2.mp3")
            .await
            .expect("read"),
        FilePrintState::Unreadable
    ));

    // Nothing is left, so a second walk has nothing to read.
    assert!(unprinted().await.is_empty());
    let summary = walk_file_fingerprints(&state, None, &pool, Duration::ZERO, SLICE)
        .await
        .expect("walk");
    assert!(summary.starts_with("0 file(s) fingerprinted, 0 could not"));
    assert!(!idle());
}

/// Each kind of media failure leads to the right outcome: only audio the
/// worker read and refused is recorded as unreadable.
#[test]
fn only_undecodable_audio_counts_as_unreadable() {
    assert!(matches!(
        Unprinted::from(MediaError::Native("bad frame".into())),
        Unprinted::Unreadable(_)
    ));
    assert!(matches!(
        Unprinted::from(MediaError::NotIsolated {
            job: "pcm",
            detail: "missing".into()
        }),
        Unprinted::NoWorker
    ));
    for err in [
        MediaError::Worker {
            job: "pcm",
            detail: "died".into(),
        },
        MediaError::Io(std::io::Error::other("offline")),
    ] {
        assert!(matches!(Unprinted::from(err), Unprinted::Transient(_)));
    }
}
