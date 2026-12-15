//! Book samples: the cache, the start rule, ranges and the single-flight
//! locks. The routes are tested through the router in `bookclerkd`.

use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

/// A made sample handed over in `parts`.
fn chunks(parts: Vec<Vec<u8>>) -> SampleChunks {
    Box::pin(futures::stream::iter(parts.into_iter().map(Ok)))
}

/// A sample's bytes, read to the end.
async fn drain(body: SampleBody) -> std::io::Result<Vec<u8>> {
    match body {
        SampleBody::Whole(bytes) => Ok(bytes),
        SampleBody::Live(mut rx) => {
            let mut out = Vec::new();
            while let Some(part) = rx.recv().await {
                out.extend_from_slice(&part?);
            }
            Ok(out)
        }
    }
}

/// Whether `dir` holds a kept sample.
fn holds_a_sample(dir: &std::path::Path) -> bool {
    std::fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .any(|entry| entry.path().extension().and_then(|e| e.to_str()) == Some(SAMPLE_EXTENSION))
}

/// Waits until `done` holds, failing after five seconds.
async fn eventually(what: &str, done: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while !done() {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

#[test]
fn chapters_off_the_copys_timeline_are_not_used() {
    assert!(on_copy_timeline(Some(3_600_000), Some(3_601_500)));
    assert!(!on_copy_timeline(Some(3_600_000), Some(3_720_000)));
    assert!(on_copy_timeline(None, Some(3_720_000)));
    assert!(on_copy_timeline(Some(3_600_000), None));
}

#[test]
fn a_short_first_chapter_is_skipped() {
    assert_eq!(sample_start(&[]), 0);
    assert_eq!(sample_start(&[0]), 0);
    // Opening credits of 40 s: the sample starts at chapter two.
    assert_eq!(sample_start(&[0, 40_000, 900_000]), 40_000);
    // A real first chapter: the sample starts at the beginning.
    assert_eq!(sample_start(&[0, OPENING_MAX_MS, 900_000]), 0);
    assert_eq!(sample_start(&[5_000, 20_000]), 20_000);
}

#[test]
fn only_top_level_chapters_mark_the_opening() {
    let chapter = |start_ms: u64, depth: u32| bookclerk_library::Chapter {
        title: format!("at {start_ms}"),
        start_ms,
        depth,
    };
    // Part One holds a 40 s first sub-chapter; the opening is the whole
    // part, so the sample starts at the beginning.
    let parts = [
        chapter(0, 0),
        chapter(0, 1),
        chapter(40_000, 1),
        chapter(1_200_000, 0),
    ];
    assert_eq!(top_level_starts(&parts), vec![0, 1_200_000]);
    assert_eq!(sample_start(&top_level_starts(&parts)), 0);
    let credits = [chapter(0, 0), chapter(30_000, 0), chapter(60_000, 1)];
    assert_eq!(sample_start(&top_level_starts(&credits)), 30_000);
}

#[tokio::test]
async fn a_flight_lock_is_forgotten_only_by_its_last_holder() {
    let service = SampleService::detached();
    let first = service.ticket("a.mp3");
    let second = service.ticket("a.mp3");
    assert!(
        Arc::ptr_eq(&first.lock, &second.lock),
        "one lock per sample"
    );
    drop(first);
    assert!(
        service.flights.lock().unwrap().contains_key("a.mp3"),
        "a waiter still needs the same lock"
    );
    drop(second);
    assert!(service.flights.lock().unwrap().is_empty());

    // A ticket whose lock the map no longer holds never removes the
    // entry that replaced it.
    let stale = service.ticket("b.mp3");
    let replacement = Arc::new(tokio::sync::Mutex::new(()));
    service
        .flights
        .lock()
        .unwrap()
        .insert("b.mp3".into(), Arc::clone(&replacement));
    drop(stale);
    assert!(service.flights.lock().unwrap().contains_key("b.mp3"));
}

#[tokio::test]
async fn a_cancelled_waiter_leaves_no_lock_behind() {
    let service = Arc::new(SampleService::detached());
    let holder = service.ticket("c.mp3");
    let guard = holder.lock.lock().await;
    let waiting = {
        let service = Arc::clone(&service);
        bookclerk_config::task::spawn(async move {
            let ticket = service.ticket("c.mp3");
            let _guard = ticket.lock.lock().await;
        })
    };
    // Let the waiter register, then cancel it while it waits.
    while Arc::strong_count(&holder.lock) < 3 {
        tokio::task::yield_now().await;
    }
    waiting.abort();
    assert!(waiting.await.unwrap_err().is_cancelled());
    drop(guard);
    drop(holder);
    assert!(service.flights.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requests_ending_together_leave_no_lock_behind() {
    let dir = tempfile::tempdir().unwrap();
    let service = Arc::new(SampleService::open(dir.path().join("samples")).unwrap());
    for round in 0..50 {
        let tasks: Vec<_> = (0..8)
            .map(|_| {
                let service = Arc::clone(&service);
                let key = format!("edition\n{round}");
                bookclerk_config::task::spawn(async move {
                    let body = service
                        .sample(&key, || async { Ok(chunks(vec![vec![1]])) })
                        .await
                        .unwrap();
                    drain(body).await.unwrap()
                })
            })
            .collect();
        for task in tasks {
            assert_eq!(task.await.unwrap(), vec![1]);
        }
        // The last write releases its lock just after its listener read
        // the end.
        eventually("a lock outlived its requests", || {
            service.flights.lock().unwrap().is_empty()
        })
        .await;
    }
}

/// A listener that leaves while its sample is being cut and written
/// still gets it kept, and leaves no lock behind once the write finishes:
/// the write is held at publication, the answer is dropped, the lock stays
/// while the write is pending, and goes once the write is released and
/// done.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_listener_that_leaves_early_still_gets_the_sample_kept() {
    let dir = tempfile::tempdir().unwrap();
    let samples = dir.path().join("samples");
    let service = Arc::new(SampleService::open(samples.clone()).unwrap());
    // Hold publication on another thread, so the write stops after staging.
    let (hold_tx, hold_rx) = std::sync::mpsc::channel::<()>();
    let (held_tx, held_rx) = std::sync::mpsc::channel::<()>();
    let publishing = Arc::clone(&service.publishing);
    let holder = bookclerk_config::task::thread(move || {
        let _held = publishing.lock().unwrap();
        held_tx.send(()).unwrap();
        hold_rx.recv().unwrap();
    });
    held_rx.recv().unwrap();
    let body = service
        .sample("edition\nheld", || async {
            Ok(chunks(vec![vec![2; 4096], vec![3; 4096]]))
        })
        .await
        .unwrap();
    assert!(matches!(body, SampleBody::Live(_)), "a new sample is live");
    // The listener leaves at once.
    drop(body);
    let staged = || {
        std::fs::read_dir(&samples)
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().starts_with('.'))
    };
    eventually("the write never staged", staged).await;
    assert_eq!(
        service.flights.lock().unwrap().len(),
        1,
        "the pending write still holds the lock"
    );
    hold_tx.send(()).unwrap();
    holder.join().unwrap();
    eventually("a lock outlived its write", || {
        service.flights.lock().unwrap().is_empty()
    })
    .await;
    assert!(holds_a_sample(&samples), "the sample was kept");
    let kept = service
        .sample("edition\nheld", || async {
            Err(SampleFailure::Unavailable(
                "must come from the cache".into(),
            ))
        })
        .await
        .unwrap();
    let SampleBody::Whole(bytes) = kept else {
        panic!("a kept sample is whole");
    };
    assert_eq!(bytes.len(), 8192);
}

/// A cut that fails before its first bytes is answered with the failure;
/// one that fails part way ends the answer with an error and keeps
/// nothing; one with no bytes is refused.
#[tokio::test]
async fn a_failed_cut_is_answered_and_not_kept() {
    let dir = tempfile::tempdir().unwrap();
    let samples = dir.path().join("samples");
    let service = SampleService::open(samples.clone()).unwrap();
    let early = service
        .sample("edition\nearly", || async {
            let parts: Vec<Result<Vec<u8>, SampleFailure>> =
                vec![Err(SampleFailure::Refused("not audio".into()))];
            Ok(Box::pin(futures::stream::iter(parts)) as SampleChunks)
        })
        .await;
    assert_eq!(
        early.err(),
        Some(SampleFailure::Refused("not audio".into()))
    );
    let late = service
        .sample("edition\nlate", || async {
            let parts: Vec<Result<Vec<u8>, SampleFailure>> = vec![
                Ok(vec![1; 16]),
                Err(SampleFailure::Refused("broken frame".into())),
            ];
            Ok(Box::pin(futures::stream::iter(parts)) as SampleChunks)
        })
        .await
        .unwrap();
    assert!(drain(late).await.is_err(), "the answer ends with an error");
    let empty = service
        .sample("edition\nempty", || async { Ok(chunks(Vec::new())) })
        .await;
    assert!(matches!(empty.err(), Some(SampleFailure::Refused(_))));
    eventually("a lock outlived a failed cut", || {
        service.flights.lock().unwrap().is_empty()
    })
    .await;
    assert!(!holds_a_sample(&samples), "no failed cut was kept");
}

#[tokio::test]
async fn a_range_answer_of_the_wrong_length_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let backend = bookclerk_storage::LocalFsBackend::new(dir.path().to_path_buf()).unwrap();
    std::fs::write(dir.path().join("f.bin"), [7u8; 32]).unwrap();
    let file = StoredFile {
        backend: Box::new(backend),
        key: "f.bin".into(),
    };
    let part = file
        .read_range(ByteSpan { offset: 4, len: 8 })
        .await
        .unwrap();
    assert_eq!(part, vec![7u8; 8]);
    assert!(file
        .read_range(ByteSpan { offset: 28, len: 8 })
        .await
        .is_err());
}

#[test]
fn store_tokens_open_only_on_the_node_that_signed_them() {
    let service = SampleService::detached();
    let path = service
        .path_for(" https://samples.example/b/a.mp3 ")
        .unwrap();
    let token = path.strip_prefix("/api/samples/").unwrap();
    assert_eq!(
        service.open_token(token).as_deref(),
        Some("https://samples.example/b/a.mp3")
    );
    assert_eq!(SampleService::detached().open_token(token), None);
    assert_eq!(service.path_for("http://samples.example/a.mp3"), None);
    assert_eq!(service.open_token("not-a-token"), None);
}

#[tokio::test]
async fn a_sample_is_made_once_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let service = SampleService::open(dir.path().join("samples")).unwrap();
    let made = AtomicUsize::new(0);
    for round in 0..3 {
        let body = service
            .sample("edition\nx", || async {
                made.fetch_add(1, Ordering::SeqCst);
                Ok(chunks(vec![vec![1, 2], vec![3]]))
            })
            .await
            .unwrap();
        // The first answer streams as it is made; later ones are kept.
        assert_eq!(matches!(body, SampleBody::Live(_)), round == 0);
        assert_eq!(drain(body).await.unwrap(), vec![1, 2, 3]);
        eventually("the sample was never kept", || {
            service.flights.lock().unwrap().is_empty()
        })
        .await;
    }
    assert_eq!(made.load(Ordering::SeqCst), 1);
    // A failure is answered and not kept.
    let failed = service
        .sample("edition\ny", || async {
            Err(SampleFailure::Refused("not audio".into()))
        })
        .await;
    assert_eq!(
        failed.err(),
        Some(SampleFailure::Refused("not audio".into()))
    );
    let again = service
        .sample("edition\ny", || async { Ok(chunks(vec![vec![9]])) })
        .await
        .unwrap();
    assert_eq!(drain(again).await.unwrap(), vec![9]);
    // A service with no folder makes the sample every time.
    let detached = SampleService::detached();
    let made = AtomicUsize::new(0);
    for _ in 0..2 {
        let body = detached
            .sample("edition\nx", || async {
                made.fetch_add(1, Ordering::SeqCst);
                Ok(chunks(vec![vec![1]]))
            })
            .await
            .unwrap();
        assert_eq!(drain(body).await.unwrap(), vec![1]);
    }
    assert_eq!(made.load(Ordering::SeqCst), 2);
}

#[test]
fn the_cache_drops_the_least_recently_served_samples_first() {
    let dir = tempfile::tempdir().unwrap();
    let old = SystemTime::now() - std::time::Duration::from_secs(3600);
    for (name, age) in [("a.mp3", 3), ("b.mp3", 2), ("c.mp3", 1)] {
        let path = dir.path().join(name);
        std::fs::write(&path, vec![0u8; 100]).unwrap();
        let when = old + std::time::Duration::from_secs(60 * (10 - age));
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }
    std::fs::write(dir.path().join(KEY_FILE), [0u8; 32]).unwrap();
    trim(dir.path(), 200);
    assert!(!dir.path().join("a.mp3").exists());
    assert!(dir.path().join("b.mp3").exists());
    assert!(dir.path().join("c.mp3").exists());
    assert!(dir.path().join(KEY_FILE).exists());
}
