//! Tests for draining streamed `fetchTitle` files.

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};

use bookclerk_plugin_abi::{
    FetchBody, FetchResume, FetchedFileRole, FetchedStream, PluginErrorCode,
};
use bookclerk_source::FetchOptions;
use tokio::io::{AsyncRead, ReadBuf};

use super::{FetchDrain, MANIFEST};

/// Fetch options over `cache` with an optional resume folder, budget and
/// cancel flag.
fn options(
    cache: &std::path::Path,
    resume: Option<&std::path::Path>,
    max: Option<u64>,
    cancel: Option<Arc<AtomicBool>>,
) -> FetchOptions {
    FetchOptions {
        download: bookclerk_source::DownloadOptions::default(),
        cache_dir: cache.to_path_buf(),
        files_dir: cache.to_path_buf(),
        max_cache_bytes: max,
        cancel,
        resume_dir: resume.map(std::path::Path::to_path_buf),
    }
}

/// A stream for `key` whose body is `bytes`, starting at `start`.
fn stream(key: &str, start: u64, bytes: &[u8]) -> FetchedStream {
    FetchedStream {
        key: key.into(),
        role: FetchedFileRole::Part,
        start_offset: start,
        body: FetchBody::bytes(bytes.to_vec()),
        ..FetchedStream::default()
    }
}

/// A reader that yields `chunks` one per read, then fails with `fail` or
/// ends; each read waits for the scheduler once first, as a remote pull
/// would.
struct Chunks {
    /// What is left to yield, in order.
    chunks: std::collections::VecDeque<Vec<u8>>,
    /// Whether the reader fails once the chunks are gone, instead of ending.
    fail: bool,
    /// Whether the next read is ready (flips every read).
    ready: bool,
    /// Reads served so far, for a test to watch.
    reads: Arc<AtomicUsize>,
}

impl Chunks {
    /// A reader of `chunks` that fails at the end when `fail`.
    fn new(chunks: &[&[u8]], fail: bool) -> (Self, Arc<AtomicUsize>) {
        let reads = Arc::new(AtomicUsize::new(0));
        (
            Self {
                chunks: chunks.iter().map(|c| c.to_vec()).collect(),
                fail,
                ready: false,
                reads: Arc::clone(&reads),
            },
            reads,
        )
    }
}

impl AsyncRead for Chunks {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if !self.ready {
            self.ready = true;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        self.ready = false;
        self.reads.fetch_add(1, Ordering::SeqCst);
        match self.chunks.pop_front() {
            Some(chunk) => {
                buf.put_slice(&chunk);
                Poll::Ready(Ok(()))
            }
            None if self.fail => Poll::Ready(Err(std::io::Error::other("connection reset"))),
            None => Poll::Ready(Ok(())),
        }
    }
}

/// A stream for `key` read from `reader`.
fn streamed(key: &str, start: u64, reader: Chunks) -> FetchedStream {
    FetchedStream {
        key: key.into(),
        role: FetchedFileRole::Part,
        start_offset: start,
        body: FetchBody::reader(Box::pin(reader)),
        ..FetchedStream::default()
    }
}

#[tokio::test]
async fn files_drain_in_order_into_a_fresh_host_folder() {
    let cache = tempfile::tempdir().unwrap();
    let stale = cache.path().join("fetched").join("part-0009");
    std::fs::create_dir_all(stale.parent().unwrap()).unwrap();
    std::fs::write(&stale, b"from an earlier fetch").unwrap();
    let drain = FetchDrain::new(&options(cache.path(), None, None, None));

    assert!(
        drain.prepare().unwrap().is_empty(),
        "nothing resumes without a resume folder"
    );
    assert!(!stale.exists(), "the folder starts empty");
    let mut files = vec![stream("part-0001", 0, b"first"), stream("cover", 0, b"jpg")];
    drain.drain(&mut files, &[]).await.unwrap();

    assert_eq!(
        drain.path_of("part-0001"),
        cache.path().join("fetched/part-0001")
    );
    assert_eq!(std::fs::read(drain.path_of("part-0001")).unwrap(), b"first");
    assert_eq!(std::fs::read(drain.path_of("cover")).unwrap(), b"jpg");
    assert!(!cache.path().join("fetched").join(MANIFEST).exists());
}

#[tokio::test]
async fn a_resumed_file_continues_where_the_last_attempt_stopped() {
    let cache = tempfile::tempdir().unwrap();
    let resume = cache.path().join("resume");
    let drain = FetchDrain::new(&options(cache.path(), Some(&resume), None, None));

    // The first attempt fails mid-stream after "hello ".
    assert!(drain.prepare().unwrap().is_empty());
    let (reader, _) = Chunks::new(&[b"hello "], true);
    let mut first = streamed("whole", 0, reader);
    first.size = Some(11);
    first.validator = Some("etag-1".into());
    let err = drain.drain(&mut [first], &[]).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Unavailable, "{err}");

    // The next offers it at 6 bytes with its validator.
    let offered = drain.prepare().unwrap();
    assert_eq!(
        offered,
        vec![FetchResume {
            key: "whole".into(),
            offset: 6,
            validator: Some("etag-1".into()),
        }]
    );
    let mut rest = stream("whole", 6, b"world");
    rest.size = Some(11);
    rest.validator = Some("etag-1".into());
    drain.drain(&mut [rest], &offered).await.unwrap();
    assert_eq!(
        std::fs::read(drain.path_of("whole")).unwrap(),
        b"hello world"
    );
}

#[tokio::test]
async fn a_guest_may_start_a_resumed_file_over() {
    let cache = tempfile::tempdir().unwrap();
    let resume = cache.path().join("resume");
    let drain = FetchDrain::new(&options(cache.path(), Some(&resume), None, None));
    drain.prepare().unwrap();
    let (reader, _) = Chunks::new(&[b"old bytes that are long"], true);
    let mut first = streamed("whole", 0, reader);
    first.size = Some(100);
    drain.drain(&mut [first], &[]).await.unwrap_err();

    let offered = drain.prepare().unwrap();
    assert_eq!(offered.len(), 1);
    let mut again = stream("whole", 0, b"new");
    again.size = Some(3);
    drain.drain(&mut [again], &offered).await.unwrap();
    assert_eq!(std::fs::read(drain.path_of("whole")).unwrap(), b"new");
}

#[tokio::test]
async fn only_files_that_can_be_told_apart_are_offered_for_resume() {
    let cache = tempfile::tempdir().unwrap();
    let resume = cache.path().join("resume");
    let drain = FetchDrain::new(&options(cache.path(), Some(&resume), None, None));
    drain.prepare().unwrap();
    // No validator and no size: a changed file could not be noticed.
    let (reader, _) = Chunks::new(&[b"abc"], true);
    drain
        .drain(&mut [streamed("part-0001", 0, reader)], &[])
        .await
        .unwrap_err();
    assert!(drain.prepare().unwrap().is_empty());

    // A size is enough; an empty file and an unreadable manifest offer
    // nothing.
    let (reader, _) = Chunks::new(&[], true);
    let mut empty = streamed("part-0002", 0, reader);
    empty.size = Some(4);
    drain.drain(&mut [empty], &[]).await.unwrap_err();
    assert!(drain.prepare().unwrap().is_empty());
    let (reader, _) = Chunks::new(&[b"ab"], true);
    let mut sized = streamed("part-0003", 0, reader);
    sized.size = Some(4);
    drain.drain(&mut [sized], &[]).await.unwrap_err();
    let offered = drain.prepare().unwrap();
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].key, "part-0003");
    assert_eq!(offered[0].offset, 2);
    assert_eq!(offered[0].validator, None);

    std::fs::write(resume.join(MANIFEST), b"not json").unwrap();
    assert!(drain.prepare().unwrap().is_empty());
}

#[tokio::test]
async fn a_start_the_host_did_not_offer_is_refused_and_the_file_starts_over() {
    let cache = tempfile::tempdir().unwrap();
    let resume = cache.path().join("resume");
    let drain = FetchDrain::new(&options(cache.path(), Some(&resume), None, None));

    /// Leaves `held` bytes of a file of `size` with `validator`, then
    /// returns what the next attempt is offered.
    async fn hold(drain: &FetchDrain, validator: Option<&str>, size: u64) -> Vec<FetchResume> {
        drain.prepare().unwrap();
        let (reader, _) = Chunks::new(&[b"held"], true);
        let mut file = streamed("whole", 0, reader);
        file.size = Some(size);
        file.validator = validator.map(str::to_string);
        drain.drain(&mut [file], &[]).await.unwrap_err();
        drain.prepare().unwrap()
    }

    /// One refused resume: its name, the guest's start, the held and the
    /// current validator, the current size (0 for unknown) and the reason.
    struct Case(
        &'static str,
        u64,
        Option<&'static str>,
        Option<&'static str>,
        u64,
        &'static str,
    );
    let cases = [
        Case(
            "unoffered offset",
            3,
            Some("v1"),
            Some("v1"),
            10,
            "different offset",
        ),
        Case(
            "changed validator",
            4,
            Some("v1"),
            Some("v2"),
            10,
            "changed",
        ),
        Case("dropped validator", 4, Some("v1"), None, 10, "changed"),
        Case("changed size", 4, None, None, 12, "changed"),
        Case("unknown size", 4, None, None, 0, "changed"),
    ];
    for Case(case, start, held_validator, now_validator, now_size, why) in cases {
        let offered = hold(&drain, held_validator, 10).await;
        assert_eq!(offered.len(), 1, "{case}");
        let mut file = stream("whole", start, b"rest");
        file.validator = now_validator.map(str::to_string);
        file.size = (now_size != 0).then_some(now_size);
        let err = drain.drain(&mut [file], &offered).await.unwrap_err();
        assert_eq!(err.code, PluginErrorCode::InvalidParams, "{case}: {err}");
        assert!(err.message.contains(why), "{case}: {err}");
        assert!(
            !drain.path_of("whole").exists(),
            "{case}: the held bytes go"
        );
        assert!(
            drain.prepare().unwrap().is_empty(),
            "{case}: nothing to resume"
        );
    }

    // A resume nobody offered, and one whose record is gone.
    drain.prepare().unwrap();
    let err = drain
        .drain(&mut [stream("cover", 2, b"x")], &[])
        .await
        .unwrap_err();
    assert!(err.message.contains("offered no resume"), "{err}");
    let offered = hold(&drain, Some("v1"), 10).await;
    std::fs::remove_file(resume.join(MANIFEST)).unwrap();
    let mut file = stream("whole", 4, b"rest");
    file.validator = Some("v1".into());
    let err = drain.drain(&mut [file], &offered).await.unwrap_err();
    assert!(err.message.contains("no record"), "{err}");
}

#[tokio::test]
async fn a_body_must_match_its_declared_size() {
    let cache = tempfile::tempdir().unwrap();
    let resume = cache.path().join("resume");
    let drain = FetchDrain::new(&options(cache.path(), Some(&resume), None, None));
    drain.prepare().unwrap();

    let mut long = stream("whole", 0, b"too many bytes");
    long.size = Some(3);
    let err = drain.drain(&mut [long], &[]).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::InvalidParams, "{err}");
    assert!(
        !drain.path_of("whole").exists(),
        "a file that lied about its size goes"
    );

    let mut short = stream("whole", 0, b"abc");
    short.size = Some(10);
    let err = drain.drain(&mut [short], &[]).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Unavailable, "{err}");
    assert!(err.message.contains("byte 3 of 10"), "{err}");
    assert_eq!(
        drain.prepare().unwrap()[0].offset,
        3,
        "a short file resumes"
    );
}

#[tokio::test]
async fn the_budget_counts_this_attempts_bytes_across_files() {
    let cache = tempfile::tempdir().unwrap();
    let drain = FetchDrain::new(&options(cache.path(), None, Some(8), None));
    drain.prepare().unwrap();

    // Refused from the declared size, before the body is opened.
    let opened = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&opened);
    let mut big = FetchedStream {
        key: "whole".into(),
        role: FetchedFileRole::Whole,
        size: Some(9),
        body: FetchBody::lazy(move || async move {
            seen.store(true, Ordering::SeqCst);
            Ok(Box::pin(std::io::Cursor::new(Vec::new())) as bookclerk_plugin_abi::FetchReader)
        }),
        ..FetchedStream::default()
    };
    let err = drain
        .drain(std::slice::from_mut(&mut big), &[])
        .await
        .unwrap_err();
    assert_eq!(err.code, PluginErrorCode::LimitExceeded, "{err}");
    assert!(!opened.load(Ordering::SeqCst), "the transfer never starts");

    // Refused as the bytes arrive, counting the earlier files too.
    let mut files = vec![
        stream("part-0001", 0, b"12345"),
        stream("part-0002", 0, b"6789"),
    ];
    let err = drain.drain(&mut files, &[]).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::LimitExceeded, "{err}");
    assert_eq!(std::fs::read(drain.path_of("part-0001")).unwrap(), b"12345");
    assert!(
        std::fs::read(drain.path_of("part-0002"))
            .unwrap()
            .is_empty(),
        "the chunk that passed the budget is not written"
    );

    // A resumed file is charged only for what this attempt adds.
    let cache = tempfile::tempdir().unwrap();
    let resume = cache.path().join("resume");
    let unbounded = FetchDrain::new(&options(cache.path(), Some(&resume), None, None));
    unbounded.prepare().unwrap();
    let (reader, _) = Chunks::new(&[b"123456"], true);
    let mut held = streamed("whole", 0, reader);
    held.size = Some(10);
    unbounded.drain(&mut [held], &[]).await.unwrap_err();
    let bounded = FetchDrain::new(&options(cache.path(), Some(&resume), Some(4), None));
    let offered = bounded.prepare().unwrap();
    let mut rest = stream("whole", 6, b"7890");
    rest.size = Some(10);
    bounded.drain(&mut [rest], &offered).await.unwrap();
    assert_eq!(
        std::fs::read(bounded.path_of("whole")).unwrap(),
        b"1234567890"
    );
}

#[tokio::test]
async fn a_cancel_stops_the_drain_between_chunks() {
    let cache = tempfile::tempdir().unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let drain = FetchDrain::new(&options(
        cache.path(),
        None,
        None,
        Some(Arc::clone(&cancel)),
    ));
    drain.prepare().unwrap();

    cancel.store(true, Ordering::SeqCst);
    let err = drain
        .drain(&mut [stream("whole", 0, b"x")], &[])
        .await
        .unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Cancelled, "{err}");
}

/// The race behind the old path replies: once the drain of a file is
/// dropped (the acquire stopped it), nothing more lands in the host's file,
/// and what is there is a prefix of the stream, ready to resume.
#[tokio::test]
async fn a_dropped_drain_leaves_a_prefix_and_writes_nothing_after() {
    let cache = tempfile::tempdir().unwrap();
    let resume = cache.path().join("resume");
    let drain = FetchDrain::new(&options(cache.path(), Some(&resume), None, None));
    drain.prepare().unwrap();
    let (reader, reads) = Chunks::new(&[b"aaaa", b"bbbb", b"cccc", b"dddd"], false);
    let mut file = streamed("whole", 0, reader);
    file.size = Some(16);
    file.validator = Some("v".into());

    {
        let mut files = [file];
        let run = drain.drain(&mut files, &[]);
        tokio::pin!(run);
        // Polls the drain until it has served two reads, then drops it.
        loop {
            tokio::select! {
                biased;
                out = &mut run => panic!("the drain finished early: {out:?}"),
                () = tokio::task::yield_now() => {}
            }
            if reads.load(Ordering::SeqCst) >= 2 {
                break;
            }
        }
    }
    let held = std::fs::read(drain.path_of("whole")).unwrap();
    tokio::task::yield_now().await;
    assert_eq!(
        std::fs::read(drain.path_of("whole")).unwrap(),
        held,
        "nothing lands later"
    );
    assert!(b"aaaabbbbccccdddd".starts_with(&held), "{held:?}");
    let offered = drain.prepare().unwrap();
    assert_eq!(offered[0].offset, u64::try_from(held.len()).unwrap());
}

/// A file the guest starts over frees the bytes held of it, so they are not
/// charged twice; one still too big for the budget is discarded, so the
/// next attempt does not hold its stale bytes.
#[tokio::test]
async fn restarted_files_are_credited_and_refused_ones_go() {
    let cache = tempfile::tempdir().unwrap();
    let resume = cache.path().join("resume");
    let unbounded = FetchDrain::new(&options(cache.path(), Some(&resume), None, None));
    unbounded.prepare().unwrap();
    assert!(
        resume.join(MANIFEST).exists(),
        "prepare marks the folder in use"
    );
    let (reader, _) = Chunks::new(&[b"123456"], true);
    let mut held = streamed("whole", 0, reader);
    held.size = Some(10);
    unbounded.drain(&mut [held], &[]).await.unwrap_err();

    // 6 held bytes plus a 4-byte budget: a 9-byte restart fits.
    let bounded = FetchDrain::new(&options(cache.path(), Some(&resume), Some(4), None));
    let offered = bounded.prepare().unwrap();
    let mut again = stream("whole", 0, b"abcdefghi");
    again.size = Some(9);
    bounded.drain(&mut [again], &offered).await.unwrap();
    assert_eq!(
        std::fs::read(bounded.path_of("whole")).unwrap(),
        b"abcdefghi"
    );

    // 9 held bytes plus 4: a 14-byte restart does not, and the file goes.
    let offered = bounded.prepare().unwrap();
    let mut big = stream("whole", 0, b"");
    big.size = Some(14);
    let err = bounded.drain(&mut [big], &offered).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::LimitExceeded, "{err}");
    assert!(!bounded.path_of("whole").exists());
    assert!(bounded.prepare().unwrap().is_empty());
}
