//! Drives the real [`MediaPool`] through the real worker binary.
//!
//! The isolation tests spawn the worker directly. This one goes through the
//! path production uses — `bookclerk-media`'s public async API, the pool's
//! permit accounting, process spawn, and reply parsing — so a regression
//! anywhere in that chain shows up here.

// Test code: unwrap/expect and plain casts are fine here.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::expect_used,
    clippy::unwrap_used
)]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use bookclerk_codecs::package_m4b_from_pcm;
use bookclerk_media::{
    Confinement, MediaJob, MediaPool, MediaPoolConfig, PackageM4bRequest, JAIL_BIN_ENV,
    JAIL_BIN_NAME,
};

const WORKER: &str = env!("CARGO_BIN_EXE_bookclerk-media-worker");

/// On Windows, AppContainer DACL mutations share `Local\bookclerk-dacl-tx`
/// (120s fail-closed). Parallel pool tests each spawn jailed workers and
/// otherwise time out waiting for a sibling. A tokio mutex is used so the
/// lock can be held across `.await` without parking a runtime worker.
#[cfg(windows)]
async fn begin_windows_confined_pool_test() -> tokio::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<tokio::sync::Mutex<()>> = std::sync::OnceLock::new();
    let lock = LOCK.get_or_init(|| tokio::sync::Mutex::new(()));
    lock.lock().await
}

/// No-op on hosts that do not share the Windows AppContainer DACL mutex.
#[cfg(not(windows))]
#[allow(clippy::unused_async)]
async fn begin_windows_confined_pool_test() {}

/// See `isolation.rs`: REQUIRE envs turn an unexpected skip into a failure.
fn confinement_available() -> bool {
    let caps = bookclerk_sandbox::capabilities();
    let self_demanded = std::env::var("BOOKCLERK_SANDBOX_REQUIRE_ENFORCEMENT")
        .is_ok_and(|value| !value.trim().is_empty());
    let spawn_demanded = std::env::var("BOOKCLERK_SANDBOX_REQUIRE_SPAWN_ENFORCEMENT")
        .is_ok_and(|value| !value.trim().is_empty());
    assert!(
        caps.filesystem || !self_demanded,
        "BOOKCLERK_SANDBOX_REQUIRE_ENFORCEMENT is set but this host cannot \
         self-confine: {} [{}]",
        caps.detail,
        caps.backend
    );
    assert!(
        caps.can_confine_guest() || !spawn_demanded,
        "BOOKCLERK_SANDBOX_REQUIRE_SPAWN_ENFORCEMENT is set but this host cannot \
         confine a guest: {} [{}]",
        caps.detail,
        caps.backend
    );
    if caps.spawn_filesystem && !caps.filesystem {
        let jail = locate_jail();
        assert!(
            jail.is_some() || !spawn_demanded,
            "spawn enforcement demanded but {JAIL_BIN_NAME} was not found"
        );
        return jail.is_some();
    }
    caps.filesystem
}

fn locate_jail() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os(JAIL_BIN_ENV) {
        if let Ok(path) = bookclerk_sandbox::require_spawn_executable(Path::new(&path)) {
            return Some(path);
        }
    }
    let worker = PathBuf::from(WORKER);
    let dir = worker.parent()?;
    let name = format!("{JAIL_BIN_NAME}{}", std::env::consts::EXE_SUFFIX);
    [dir.join(&name), dir.join("..").join(&name)]
        .into_iter()
        .find_map(|candidate| bookclerk_sandbox::require_spawn_executable(&candidate).ok())
}

fn confined_pool(workers: usize, confinement: Confinement) -> MediaPool {
    if let Some(jail) = locate_jail() {
        std::env::set_var(JAIL_BIN_ENV, &jail);
    }
    MediaPool::new(MediaPoolConfig {
        workers,
        confinement,
        worker_bin: Some(PathBuf::from(WORKER)),
    })
}

/// The strictest mode this host can actually satisfy.
fn supported_confinement() -> Confinement {
    if confinement_available() {
        Confinement::Required
    } else {
        Confinement::BestEffort
    }
}

fn make_audiobook(path: &Path, seconds: usize) {
    let sample_rate = 44_100usize;
    let pcm: Vec<i16> = (0..sample_rate * seconds)
        .map(|n| {
            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
            let value = ((n as f32 / 40.0).sin() * 2_000.0) as i16;
            value
        })
        .collect();
    package_m4b_from_pcm(
        &pcm,
        u32::try_from(sample_rate).expect("sample rate fits u32"),
        1,
        path,
        &[("One".to_string(), 0)],
    )
    .expect("build fixture audiobook");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pool_runs_a_real_encode_in_a_confined_worker() {
    let _serial = begin_windows_confined_pool_test().await;
    if !confinement_available() {
        eprintln!("skipping: no guest confinement on this host");
        return;
    }

    let cache = tempfile::tempdir().expect("tempdir");
    let out = tempfile::tempdir().expect("tempdir");
    let input = cache.path().join("book.m4b");
    make_audiobook(&input, 2);

    let pool = confined_pool(2, Confinement::Required);
    assert!(
        pool.has_worker(),
        "pool should have found the worker binary"
    );

    let output = out.path().join("book.mp3");
    let result = pool
        .run(MediaJob::EncodeMp3 {
            input: input.clone(),
            output: output.clone(),
            lame: Box::default(),
            max_sample_rate: None,
            max_output_bytes: None,
        })
        .await
        .expect("encode through the pool");

    assert_eq!(result, bookclerk_media::MediaJobOutput::File);
    let encoded = std::fs::metadata(&output).expect("encoded file");
    assert!(
        encoded.len() > 1_000,
        "encoded MP3 is implausibly small: {} bytes",
        encoded.len()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pool_runs_jobs_concurrently_up_to_its_capacity() {
    let _serial = begin_windows_confined_pool_test().await;
    if !confinement_available() {
        eprintln!("skipping: no guest confinement on this host");
        return;
    }

    let cache = tempfile::tempdir().expect("tempdir");
    let out = tempfile::tempdir().expect("tempdir");
    let input = cache.path().join("book.m4b");
    make_audiobook(&input, 4);

    let pool = Arc::new(confined_pool(3, Confinement::Required));
    let in_flight = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));

    let mut handles = Vec::new();
    for n in 0..6 {
        let pool = Arc::clone(&pool);
        let in_flight = Arc::clone(&in_flight);
        let peak = Arc::clone(&peak);
        let input = input.clone();
        let output = out.path().join(format!("book-{n}.mp3"));
        handles.push(tokio::spawn(async move {
            let running = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(running, Ordering::SeqCst);
            let result = pool
                .run(MediaJob::EncodeMp3 {
                    input,
                    output,
                    lame: Box::default(),
                    max_sample_rate: None,
                    max_output_bytes: None,
                })
                .await;
            in_flight.fetch_sub(1, Ordering::SeqCst);
            result
        }));
    }

    for handle in handles {
        handle
            .await
            .expect("task joined")
            .expect("job succeeded through the pool");
    }

    // Every job wrote its own file, so none of them clobbered another.
    for n in 0..6 {
        let path = out.path().join(format!("book-{n}.mp3"));
        assert!(path.exists(), "missing output for job {n}");
    }
    assert!(
        peak.load(Ordering::SeqCst) > 1,
        "jobs never overlapped; the pool is not running work concurrently"
    );
}

/// Packaging stages the concatenated AAC payload through a scratch file before
/// it can know the final sample table. That scratch has to land inside the
/// job's declared write directory: the jail grants the output's parent and
/// nothing else, so a scratch file in the system temp directory is denied and
/// packaging fails for every book.
///
/// Both packaging paths stage this way — lossless remux of AAC parts, and
/// transcode of anything else — so both are driven here.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pool_packages_m4b_in_a_confined_worker() {
    let _serial = begin_windows_confined_pool_test().await;
    if !confinement_available() {
        eprintln!("skipping: no guest confinement on this host");
        return;
    }

    let cache = tempfile::tempdir().expect("tempdir");
    let out = tempfile::tempdir().expect("tempdir");
    let pool = confined_pool(2, Confinement::Required);

    // AAC parts take the lossless remux path.
    let mut parts = Vec::new();
    for n in 0..2 {
        let part = cache.path().join(format!("part-{n}.m4b"));
        make_audiobook(&part, 1);
        parts.push(part);
    }
    let remuxed = out.path().join("remuxed/book.m4b");
    let result = pool
        .run(MediaJob::PackageM4b {
            request: Box::new(PackageM4bRequest {
                parts: parts.clone(),
                output: remuxed.clone(),
                chapter_titles: vec!["One".into(), "Two".into()],
                keep_codec: false,
            }),
        })
        .await
        .expect("remux AAC parts through the pool");
    let bookclerk_media::MediaJobOutput::FileWithChapters { chapters, .. } = result else {
        panic!("packaging answers with its chapters: {result:?}");
    };
    assert_eq!(chapters.len(), 2);
    assert!(
        std::fs::metadata(&remuxed).expect("remuxed file").len() > 1_000,
        "remuxed M4B is implausibly small"
    );

    // MP3 parts take the transcode path, which stages through its own scratch.
    let mut mp3_parts = Vec::new();
    for (n, part) in parts.iter().enumerate() {
        let mp3 = cache.path().join(format!("part-{n}.mp3"));
        pool.run(MediaJob::EncodeMp3 {
            input: part.clone(),
            output: mp3.clone(),
            lame: Box::default(),
            max_sample_rate: None,
            max_output_bytes: None,
        })
        .await
        .expect("encode fixture part");
        mp3_parts.push(mp3);
    }
    let transcoded = out.path().join("transcoded/book.m4b");
    pool.run(MediaJob::PackageM4b {
        request: Box::new(PackageM4bRequest {
            parts: mp3_parts,
            output: transcoded.clone(),
            chapter_titles: vec!["One".into(), "Two".into()],
            keep_codec: false,
        }),
    })
    .await
    .expect("transcode MP3 parts through the pool");
    assert!(
        std::fs::metadata(&transcoded)
            .expect("transcoded file")
            .len()
            > 1_000,
        "transcoded M4B is implausibly small"
    );

    // The scratch files are temporary, so packaging must not leave them behind
    // in the destination it was granted.
    for dir in [remuxed.parent().unwrap(), transcoded.parent().unwrap()] {
        let leftovers: Vec<_> = std::fs::read_dir(dir)
            .expect("read output dir")
            .filter_map(|entry| entry.ok().map(|entry| entry.file_name()))
            .filter(|name| name != "book.m4b")
            .collect();
        assert!(
            leftovers.is_empty(),
            "packaging left scratch files in {}: {leftovers:?}",
            dir.display()
        );
    }
}

/// A config reload swaps the process-wide pool. Work already holding a handle to
/// the old one has to keep running on it — that is what makes the swap a drain
/// rather than an interruption.
///
/// The handle is taken before the swap and used after it, so the test proves the
/// ordering without depending on how long an encode happens to take.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retired_pool_still_finishes_the_work_it_was_holding() {
    let _serial = begin_windows_confined_pool_test().await;
    if !confinement_available() {
        eprintln!("skipping: no guest confinement on this host");
        return;
    }

    let cache = tempfile::tempdir().expect("tempdir");
    let out = tempfile::tempdir().expect("tempdir");
    let input = cache.path().join("book.m4b");
    make_audiobook(&input, 2);

    bookclerk_media::replace_pool(confined_pool(2, Confinement::Required));

    // Stands in for a job that has already started: it took its handle, so the
    // reload below cannot pull the pool out from under it.
    let running = bookclerk_media::pool();
    assert_eq!(running.capacity(), 2);

    let retired = bookclerk_media::replace_pool(confined_pool(5, Confinement::Required))
        .expect("a pool was installed");
    assert_eq!(
        bookclerk_media::pool().capacity(),
        5,
        "new work should see the reloaded pool"
    );
    assert_eq!(
        retired.capacity(),
        2,
        "the retired pool should be the one that was running"
    );

    // The retired pool is unreachable to new callers but still fully functional
    // for the job that held it, all the way through a real confined worker.
    let output = out.path().join("book.mp3");
    running
        .run(MediaJob::EncodeMp3 {
            input,
            output: output.clone(),
            lame: Box::default(),
            max_sample_rate: None,
            max_output_bytes: None,
        })
        .await
        .expect("a retired pool must finish the job it was holding");
    assert!(
        std::fs::metadata(&output).expect("encoded file").len() > 1_000,
        "encoded MP3 is implausibly small"
    );
}

/// Runs everywhere, including hosts that cannot confine: what it checks is that
/// a failing job reports its own error and leaves the permits intact, which is
/// pool behaviour rather than jail behaviour.
#[tokio::test]
async fn pool_surfaces_a_job_failure_without_killing_the_caller() {
    let _serial = begin_windows_confined_pool_test().await;
    let cache = tempfile::tempdir().expect("tempdir");
    let out = tempfile::tempdir().expect("tempdir");
    let pool = confined_pool(1, supported_confinement());

    // Path must exist so spawn-time jails (Windows AppContainer) do not reject
    // the allowlist before the worker runs. Contents are deliberately not audio.
    let garbage = cache.path().join("not-audio.mp3");
    std::fs::write(&garbage, b"this is not an audiobook").expect("write garbage");
    let err = pool
        .run(MediaJob::PackageM4b {
            request: Box::new(PackageM4bRequest {
                parts: vec![garbage],
                output: out.path().join("book.m4b"),
                chapter_titles: vec![],
                keep_codec: false,
            }),
        })
        .await
        .expect_err("packaging garbage should fail");
    let msg = err.to_string();
    assert!(
        msg.contains("not-audio")
            || msg.contains("probe failed")
            || msg.contains("unsupported")
            || msg.contains("format"),
        "error should identify the bad input or probe failure: {msg}"
    );

    // The pool is still usable afterwards: a crashed or failing job must not
    // poison the permit accounting.
    let input = cache.path().join("book.m4b");
    make_audiobook(&input, 1);
    let output = out.path().join("ok.mp3");
    pool.run(MediaJob::EncodeMp3 {
        input,
        output: output.clone(),
        lame: Box::default(),
        max_sample_rate: None,
        max_output_bytes: None,
    })
    .await
    .expect("pool still works after a failed job");
    assert!(output.exists());
}

/// A 1×1 opaque PNG.
const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pool_processes_covers_concurrently_on_one_worker() {
    let _serial = begin_windows_confined_pool_test().await;
    let pool = Arc::new(confined_pool(2, supported_confinement()));
    assert!(pool.has_worker(), "{}", pool.summary());

    // The worker's own JPEG output is a valid JPEG input too.
    let set = pool
        .process_cover(PNG.to_vec(), bookclerk_media::CoverSizes::all())
        .await
        .expect("png");
    let jpeg = set
        .get(bookclerk_media::CoverSize::Full)
        .expect("full")
        .to_vec();
    let mut tasks = Vec::new();
    for n in 0..8 {
        let pool = Arc::clone(&pool);
        let input = if n % 2 == 0 {
            PNG.to_vec()
        } else {
            jpeg.clone()
        };
        tasks.push(tokio::spawn(async move {
            pool.process_cover(input, bookclerk_media::CoverSizes::all())
                .await
        }));
    }
    for task in tasks {
        let set = task.await.expect("join").expect("cover");
        assert_eq!((set.width, set.height), (1, 1));
        for size in bookclerk_media::CoverSize::ALL {
            assert!(set
                .get(size)
                .is_some_and(|jpeg| jpeg.starts_with(&[0xFF, 0xD8, 0xFF])));
        }
    }

    // A refusal answers that cover only; the worker keeps serving.
    let err = pool
        .process_cover(
            b"<svg onload=alert(1)>".to_vec(),
            bookclerk_media::CoverSizes::all(),
        )
        .await
        .expect_err("refused");
    assert!(
        matches!(err, bookclerk_media::MediaError::Cover(_)),
        "{err:?}"
    );
    pool.process_cover(PNG.to_vec(), bookclerk_media::CoverSizes::all())
        .await
        .expect("still up");
}

/// A file on local disk, read by range the way a storage plugin would be.
struct LocalFile(PathBuf);

impl bookclerk_media::RangeSource for LocalFile {
    async fn read_range(&self, span: bookclerk_media::ByteSpan) -> std::io::Result<Vec<u8>> {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = std::fs::File::open(&self.0)?;
        file.seek(SeekFrom::Start(span.offset))?;
        let mut bytes = vec![0; usize::try_from(span.len).expect("span fits")];
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}

/// Tags written by the fix-up job come back through the tag worker: the
/// worker opens no file, so every byte it parses is one this test's
/// `LocalFile` handed over by range.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pool_reads_back_the_tags_fixup_wrote() {
    let _serial = begin_windows_confined_pool_test().await;
    let cache = tempfile::tempdir().expect("tempdir");
    let out = tempfile::tempdir().expect("tempdir");
    let input = cache.path().join("book.m4b");
    make_audiobook(&input, 3);

    let pool = confined_pool(2, supported_confinement());
    assert!(pool.has_worker(), "pool should have found the worker");

    let mut outputs = Vec::new();
    let m4b = out.path().join("tagged.m4b");
    let mp3 = out.path().join("encoded.mp3");
    pool.run(MediaJob::EncodeMp3 {
        input: input.clone(),
        output: mp3.clone(),
        lame: Box::default(),
        max_sample_rate: None,
        max_output_bytes: None,
    })
    .await
    .expect("encode");
    // Audio too long for a second copy is tagged where it lies.
    let in_place = out.path().join("in_place.m4b");
    std::fs::copy(&input, &in_place).expect("copy");
    for (source, output) in [
        (input.clone(), m4b),
        (mp3, out.path().join("tagged.mp3")),
        (in_place.clone(), in_place),
    ] {
        pool.run(MediaJob::Fixup {
            request: Box::new(bookclerk_media::FixupRequest {
                input: source,
                output: output.clone(),
                title: "The Book".into(),
                author: Some("An Author".into()),
                narrator: Some("A Narrator".into()),
                cover: None,
                chapters: vec![("One".into(), 0), ("Two".into(), 1_500)],
                replace_chapters: true,
                subtitle: None,
                publisher: None,
                year: Some("2011".into()),
                genre: None,
                series: None,
                series_index: None,
                asin: Some("B000000001".into()),
                isbn: None,
                description: None,
                language: None,
                tool: None,
                keep_album: false,
            }),
        })
        .await
        .expect("fixup");
        outputs.push(output);
    }

    let records = futures::future::join_all(outputs.iter().map(|path| {
        let pool = &pool;
        async move {
            let size = std::fs::metadata(path).expect("size").len();
            pool.read_tags(size, &LocalFile(path.clone())).await
        }
    }))
    .await;

    for (path, record) in outputs.iter().zip(records) {
        let record = record.unwrap_or_else(|err| panic!("{}: {err}", path.display()));
        let has = |field: bookclerk_tags::TagField, value: &str| {
            record
                .entries
                .iter()
                .any(|entry| entry.field == field && entry.value == value)
        };
        assert!(
            has(bookclerk_tags::TagField::Title, "The Book"),
            "{record:?}"
        );
        assert!(
            has(bookclerk_tags::TagField::Artist, "An Author"),
            "{record:?}"
        );
        assert!(
            has(bookclerk_tags::TagField::Composer, "A Narrator"),
            "{record:?}"
        );
        let titles: Vec<&str> = record.chapters.iter().map(|c| c.title.as_str()).collect();
        if record.container == bookclerk_tags::Container::Mp4 {
            assert_eq!(titles, ["One", "Two"], "{record:?}");
            assert_eq!(record.chapters[1].start_ms, 1_500);
        }
        let duration = record.duration.expect("duration");
        if record.container == bookclerk_tags::Container::Mp4 {
            assert!((2_800..3_300).contains(&duration.ms), "{duration:?}");
        } else {
            // The whole short MP3 fits the first window, so every frame is
            // counted rather than estimated.
            assert_eq!(duration.precision, bookclerk_tags::DurationPrecision::Exact);
            assert!(duration.ms > 1_000, "{duration:?}");
        }
        assert_eq!(record.region.version, bookclerk_tags::REGION_HASH_VERSION);
    }

    // Garbage is refused as a tag error, and the worker keeps serving.
    let junk = out.path().join("junk.bin");
    std::fs::write(&junk, b"not audio at all").expect("write");
    let err = pool
        .read_tags(16, &LocalFile(junk))
        .await
        .expect_err("refused");
    assert!(
        matches!(err, bookclerk_media::MediaError::Tags(_)),
        "{err:?}"
    );
    let again = pool
        .read_tags(
            std::fs::metadata(&outputs[0]).expect("size").len(),
            &LocalFile(outputs[0].clone()),
        )
        .await
        .expect("worker still serving");
    assert_eq!(again.container, bookclerk_tags::Container::Mp4);
}

/// A player's PCM comes from the confined worker, which opens no file:
/// a whole M4B decodes, and a stream opened at a later position starts
/// there and holds the rest.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pool_streams_pcm_for_a_player_from_a_confined_worker() {
    let _serial = begin_windows_confined_pool_test().await;
    let cache = tempfile::tempdir().expect("tempdir");
    let input = cache.path().join("book.m4b");
    make_audiobook(&input, 3);
    let size = std::fs::metadata(&input).expect("size").len();
    let pool = confined_pool(1, supported_confinement());
    assert!(pool.has_worker(), "pool should have found the worker");

    let frames = |start_ms: u64| {
        let pool = &pool;
        let input = input.clone();
        async move {
            let mut stream = pool
                .open_pcm(size, start_ms, LocalFile(input))
                .await
                .expect("open pcm");
            let header = stream.header();
            let mut samples = 0usize;
            while let Some(chunk) = stream.next_chunk().await {
                samples += chunk.expect("chunk").len();
            }
            (header, samples / usize::from(header.channels))
        }
    };
    let (whole, all) = frames(0).await;
    assert_eq!(whole.sample_rate, 44_100);
    assert_eq!(whole.channels, 1);
    assert_eq!(whole.start_ms, 0);
    assert!(
        whole
            .duration_ms
            .is_some_and(|ms| (2_900..=3_100).contains(&ms)),
        "{whole:?}"
    );
    assert!(
        (44_100 * 3 - 4_096..=44_100 * 3 + 4_096).contains(&all),
        "{all}"
    );

    let (later, rest) = frames(2_000).await;
    assert!((1_950..=2_000).contains(&later.start_ms), "{later:?}");
    let expected = (3_000 - usize::try_from(later.start_ms).expect("fits")) * 441 / 10;
    assert!(rest.abs_diff(expected) <= 4_096, "{rest} vs {expected}");

    let junk = cache.path().join("junk.bin");
    std::fs::write(&junk, vec![9u8; 2048]).expect("write");
    let err = pool
        .open_pcm(2048, 0, LocalFile(junk))
        .await
        .expect_err("refused");
    assert!(
        matches!(err, bookclerk_media::MediaError::Native(_)),
        "{err:?}"
    );
}

/// With isolation off every kind of media work still goes to the worker, just
/// without a jail: the host has no codecs to fall back on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn turning_isolation_off_still_uses_the_worker() {
    let dir = tempfile::tempdir().expect("tempdir");
    let input = dir.path().join("book.m4b");
    make_audiobook(&input, 2);
    let size = std::fs::metadata(&input).expect("size").len();
    let pool = confined_pool(1, Confinement::Off);
    assert!(pool.has_worker(), "{}", pool.summary());
    assert!(!pool.summary().contains("jail="), "{}", pool.summary());

    let mp3 = dir.path().join("book.mp3");
    pool.run(MediaJob::EncodeMp3 {
        input: input.clone(),
        output: mp3.clone(),
        lame: Box::default(),
        max_sample_rate: None,
        max_output_bytes: None,
    })
    .await
    .expect("encode");
    assert!(std::fs::metadata(&mp3).expect("mp3").len() > 1_000);
    let record = pool
        .read_tags(size, &LocalFile(input.clone()))
        .await
        .expect("tags");
    assert_eq!(record.container, bookclerk_tags::Container::Mp4);
    let cover = pool
        .process_cover(PNG.to_vec(), bookclerk_media::CoverSizes::all())
        .await
        .expect("cover");
    assert_eq!((cover.width, cover.height), (1, 1));
    let mut pcm = pool
        .open_pcm(size, 0, LocalFile(input))
        .await
        .expect("open pcm");
    let first = pcm.next_chunk().await.expect("a chunk").expect("decoded");
    assert!(!first.is_empty());
}
