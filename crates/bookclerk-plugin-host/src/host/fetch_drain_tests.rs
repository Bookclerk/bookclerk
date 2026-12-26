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
        budget: max.map(|max| {
            Arc::new(bookclerk_source::FixedScratch(max))
                as Arc<dyn bookclerk_source::ScratchBudget>
        }),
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
    let drained = drain.drain(&mut files, &[]).await.unwrap();
    assert_eq!(drained.received, 8, "every file's bytes");
    assert_eq!(drained.format, "unknown", "neither format is known");

    assert_eq!(
        drain.path_of("part-0001", None),
        cache.path().join("fetched/part-0001")
    );
    assert_eq!(
        std::fs::read(drain.path_of("part-0001", None)).unwrap(),
        b"first"
    );
    assert_eq!(std::fs::read(drain.path_of("cover", None)).unwrap(), b"jpg");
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
    let drained = drain.drain(&mut [rest], &offered).await.unwrap();
    assert_eq!(drained.received, 5, "held bytes are not counted again");
    assert_eq!(
        std::fs::read(drain.path_of("whole", None)).unwrap(),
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
    assert_eq!(std::fs::read(drain.path_of("whole", None)).unwrap(), b"new");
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
            !drain.path_of("whole", None).exists(),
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
        !drain.path_of("whole", None).exists(),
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

/// A reader that fails at once with the guest's error, as a lazy body
/// whose opener failed reads on the host.
struct GuestFailure(Option<bookclerk_plugin_abi::PluginError>);

impl AsyncRead for GuestFailure {
    fn poll_read(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        _buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.0.take() {
            Some(err) => Poll::Ready(Err(std::io::Error::other(err))),
            None => Poll::Ready(Ok(())),
        }
    }
}

/// A body that fails with the guest's own error keeps its code and retry
/// delay, so a store's "slow down" pauses the account instead of reading
/// as a generic failure; a plain read error is `unavailable`.
#[tokio::test]
async fn a_failed_body_keeps_the_guests_error_code() {
    let cache = tempfile::tempdir().unwrap();
    let drain = FetchDrain::new(&options(cache.path(), None, None, None));
    drain.prepare().unwrap();

    let wait = std::time::Duration::from_secs(30);
    let mut file = stream("whole", 0, b"");
    file.body = FetchBody::reader(Box::pin(GuestFailure(Some(
        bookclerk_plugin_abi::PluginError::rate_limited("store throttled", Some(wait)),
    ))));
    let err = drain.drain(&mut [file], &[]).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::RateLimited, "{err}");
    assert_eq!(err.retry_after(), Some(wait));
    assert!(err.message.contains("whole"), "{err}");

    let (reader, _) = Chunks::new(&[], true);
    let err = drain
        .drain(&mut [streamed("whole", 0, reader)], &[])
        .await
        .unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Unavailable, "{err}");
    assert!(err.message.contains("connection reset"), "{err}");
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
    assert_eq!(
        std::fs::read(drain.path_of("part-0001", None)).unwrap(),
        b"12345"
    );
    assert!(
        std::fs::read(drain.path_of("part-0002", None))
            .unwrap()
            .is_empty(),
        "the chunk that passed the budget is not written"
    );

    // The budget covers held bytes plus new ones: 6 held and 4 new fit 10,
    // not 9.
    let cache = tempfile::tempdir().unwrap();
    let resume = cache.path().join("resume");
    let unbounded = FetchDrain::new(&options(cache.path(), Some(&resume), None, None));
    unbounded.prepare().unwrap();
    let (reader, _) = Chunks::new(&[b"123456"], true);
    let mut held = streamed("whole", 0, reader);
    held.size = Some(10);
    unbounded.drain(&mut [held], &[]).await.unwrap_err();
    let tight = FetchDrain::new(&options(cache.path(), Some(&resume), Some(9), None));
    let offered = tight.prepare().unwrap();
    let mut rest = stream("whole", 6, b"7890");
    rest.size = Some(10);
    let err = tight.drain(&mut [rest], &offered).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::LimitExceeded, "{err}");
    let bounded = FetchDrain::new(&options(cache.path(), Some(&resume), Some(10), None));
    let offered = bounded.prepare().unwrap();
    let mut rest = stream("whole", 6, b"7890");
    rest.size = Some(10);
    bounded.drain(&mut [rest], &offered).await.unwrap();
    assert_eq!(
        std::fs::read(bounded.path_of("whole", None)).unwrap(),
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

    /// Yields one chunk per read and sets the cancel flag after the first.
    struct CancelsAfterFirst(Chunks, Arc<AtomicBool>);
    impl AsyncRead for CancelsAfterFirst {
        fn poll_read(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            let polled = Pin::new(&mut self.0).poll_read(cx, buf);
            if polled.is_ready() {
                self.1.store(true, Ordering::SeqCst);
            }
            polled
        }
    }
    let (chunks, reads) = Chunks::new(&[b"aaaa", b"bbbb", b"cccc"], false);
    let mut file = FetchedStream {
        key: "whole".into(),
        role: FetchedFileRole::Whole,
        body: FetchBody::reader(Box::pin(CancelsAfterFirst(chunks, Arc::clone(&cancel)))),
        ..FetchedStream::default()
    };
    let err = drain
        .drain(std::slice::from_mut(&mut file), &[])
        .await
        .unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Cancelled, "{err}");
    assert_eq!(reads.load(Ordering::SeqCst), 1, "no read after the cancel");
    assert_eq!(
        std::fs::read(drain.path_of("whole", None)).unwrap(),
        b"aaaa",
        "the chunk read before the cancel is kept"
    );

    // A drain that starts cancelled pulls nothing.
    let err = drain
        .drain(&mut [stream("cover", 0, b"x")], &[])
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
    let held = std::fs::read(drain.path_of("whole", None)).unwrap();
    tokio::task::yield_now().await;
    assert_eq!(
        std::fs::read(drain.path_of("whole", None)).unwrap(),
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

    // 6 held bytes and a 9-byte budget: a 9-byte restart fits, since the
    // held bytes go first.
    let bounded = FetchDrain::new(&options(cache.path(), Some(&resume), Some(9), None));
    let offered = bounded.prepare().unwrap();
    let mut again = stream("whole", 0, b"abcdefghi");
    again.size = Some(9);
    bounded.drain(&mut [again], &offered).await.unwrap();
    assert_eq!(
        std::fs::read(bounded.path_of("whole", None)).unwrap(),
        b"abcdefghi"
    );

    // A 14-byte restart does not fit, and the held file goes either way.
    let offered = bounded.prepare().unwrap();
    let mut big = stream("whole", 0, b"");
    big.size = Some(14);
    let err = bounded.drain(&mut [big], &offered).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::LimitExceeded, "{err}");
    assert!(!bounded.path_of("whole", None).exists());
    assert!(bounded.prepare().unwrap().is_empty());
}

/// A held file the next reply no longer lists is dropped before the budget
/// is judged, so a retry that sends another set of files is not refused for
/// bytes it will never resume.
#[tokio::test]
async fn held_files_the_reply_drops_do_not_count() {
    let cache = tempfile::tempdir().unwrap();
    let resume = cache.path().join("resume");
    let first = FetchDrain::new(&options(cache.path(), Some(&resume), None, None));
    first.prepare().unwrap();
    let (reader, _) = Chunks::new(&[b"12345678"], true);
    let mut part = streamed("part-0001", 0, reader);
    part.size = Some(10);
    first.drain(&mut [part], &[]).await.unwrap_err();
    assert!(first.path_of("part-0001", None).exists());

    // 8 held bytes of a part and a 10-byte budget: a 10-byte whole file fits
    // once the part it replaces is gone.
    let bounded = FetchDrain::new(&options(cache.path(), Some(&resume), Some(10), None));
    let offered = bounded.prepare().unwrap();
    let mut whole = stream("whole", 0, b"abcdefghij");
    whole.size = Some(10);
    bounded.drain(&mut [whole], &offered).await.unwrap();
    assert!(!bounded.path_of("part-0001", None).exists());
    assert_eq!(
        std::fs::read(bounded.path_of("whole", None)).unwrap(),
        b"abcdefghij"
    );
}

/// An earlier attempt's archive expansions are removed before a drain, so
/// they never sit uncounted beside the budget.
#[tokio::test]
async fn earlier_expansions_are_cleared_before_a_drain() {
    let cache = tempfile::tempdir().unwrap();
    let resume = cache.path().join("resume");
    let drain = FetchDrain::new(&options(cache.path(), Some(&resume), Some(10), None));
    drain.prepare().unwrap();
    for key in ["zip", "dropped"] {
        let unpacked = drain.unpack_dir(key);
        std::fs::create_dir_all(&unpacked).unwrap();
        std::fs::write(unpacked.join("01.mp3"), [0u8; 64]).unwrap();
    }
    let mut whole = stream("whole", 0, b"abcdefghij");
    whole.size = Some(10);
    drain.drain(&mut [whole], &[]).await.unwrap();
    assert!(!drain.unpack_dir("zip").exists());
    assert!(!drain.unpack_dir("dropped").exists());
}

/// Every file the guest starts over gives its held bytes back before any
/// file is judged against the budget, wherever it sits in the reply.
#[tokio::test]
async fn restarts_later_in_a_reply_are_credited_first() {
    let cache = tempfile::tempdir().unwrap();
    let resume = cache.path().join("resume");
    let first = FetchDrain::new(&options(cache.path(), Some(&resume), None, None));
    first.prepare().unwrap();
    let (reader, _) = Chunks::new(&[b"12345678"], true);
    let mut held = streamed("part-0002", 0, reader);
    held.size = Some(10);
    first.drain(&mut [held], &[]).await.unwrap_err();

    // 8 held bytes of part 2 and a 10-byte budget: a new 3-byte part 1
    // fits because part 2, listed after it, starts over at 7 bytes.
    let bounded = FetchDrain::new(&options(cache.path(), Some(&resume), Some(10), None));
    let offered = bounded.prepare().unwrap();
    let mut one = stream("part-0001", 0, b"abc");
    one.size = Some(3);
    let mut two = stream("part-0002", 0, b"defghij");
    two.size = Some(7);
    bounded.drain(&mut [one, two], &offered).await.unwrap();
    assert_eq!(
        std::fs::read(bounded.path_of("part-0002", None)).unwrap(),
        b"defghij"
    );
}

/// A drain whose acquire is already cancelled changes nothing on disk, not
/// even the held files the reply no longer lists.
#[tokio::test]
async fn a_cancelled_drain_keeps_what_is_held() {
    let cache = tempfile::tempdir().unwrap();
    let resume = cache.path().join("resume");
    let first = FetchDrain::new(&options(cache.path(), Some(&resume), None, None));
    first.prepare().unwrap();
    let (reader, _) = Chunks::new(&[b"1234"], true);
    let mut part = streamed("part-0001", 0, reader);
    part.size = Some(10);
    first.drain(&mut [part], &[]).await.unwrap_err();

    let cancel = Arc::new(AtomicBool::new(true));
    let cancelled = FetchDrain::new(&options(cache.path(), Some(&resume), None, Some(cancel)));
    let offered = cancelled.prepare().unwrap();
    let mut whole = stream("whole", 0, b"abc");
    whole.role = FetchedFileRole::Whole;
    let err = cancelled.drain(&mut [whole], &offered).await.unwrap_err();
    assert_eq!(err.code, PluginErrorCode::Cancelled, "{err}");
    assert!(cancelled.path_of("part-0001", None).exists());
    assert_eq!(cancelled.prepare().unwrap().len(), 1);
}

/// Drained files carry the extension acquire reads their format from: from
/// the guest's content type when it is on the list, else from their first
/// bytes; a resumed file keeps its name, and a file started over under
/// another format leaves no stale copy.
#[tokio::test]
async fn drained_files_are_named_for_their_format() {
    let cache = tempfile::tempdir().unwrap();
    let resume = cache.path().join("resume");
    let drain = FetchDrain::new(&options(cache.path(), Some(&resume), None, None));
    drain.prepare().unwrap();

    let typed = |key: &str, role, content_type: Option<&str>, bytes: &[u8]| FetchedStream {
        key: key.into(),
        role,
        content_type: content_type.map(str::to_string),
        body: FetchBody::bytes(bytes.to_vec()),
        ..FetchedStream::default()
    };
    let mut files = vec![
        typed(
            "whole",
            FetchedFileRole::Whole,
            Some("audio/mp4; codecs=mp4a"),
            b"m4b",
        ),
        typed("cover", FetchedFileRole::Cover, Some("IMAGE/JPEG"), b"jpg"),
        typed(
            "catalog-record",
            FetchedFileRole::CatalogRecord,
            None,
            b"{}",
        ),
        typed(
            "annotations",
            FetchedFileRole::Annotations,
            Some("text/x-unknown"),
            b"[]",
        ),
    ];
    let drained = drain.drain(&mut files, &[]).await.unwrap();
    assert_eq!(drained.format, "m4b", "covers and records do not count");
    let paths = drained.paths;
    assert_eq!(paths["whole"], resume.join("whole.m4b"));
    assert_eq!(paths["cover"], resume.join("cover.jpg"));
    assert_eq!(paths["catalog-record"], resume.join("catalog-record"));
    assert_eq!(paths["annotations"], resume.join("annotations"));

    let mut parts = vec![
        typed("part-0001", FetchedFileRole::Part, Some("audio/mp4"), b"a"),
        typed("part-0002", FetchedFileRole::Part, None, b"ID3\x04rest"),
    ];
    let drained = drain.drain(&mut parts, &[]).await.unwrap();
    assert_eq!(drained.format, "mixed");
    let paths = drained.paths;
    assert_eq!(paths["part-0001"], resume.join("part-0001.m4a"));
    assert_eq!(paths["part-0002"], resume.join("part-0002.mp3"));

    // Sniffed MP4 audio is named for its role, as a content type names it.
    let mut sniffed = vec![
        typed(
            "edition",
            FetchedFileRole::Whole,
            None,
            b"\0\0\0\x20ftypisom",
        ),
        typed(
            "part-0009",
            FetchedFileRole::Part,
            None,
            b"\0\0\0\x20ftypM4A ",
        ),
        typed(
            "part-0010",
            FetchedFileRole::Part,
            None,
            b"\0\0\0\x20ftypM4B ",
        ),
    ];
    let paths = drain.drain(&mut sniffed, &[]).await.unwrap().paths;
    assert_eq!(paths["edition"], resume.join("edition.m4b"));
    assert_eq!(paths["part-0009"], resume.join("part-0009.m4a"));
    assert_eq!(paths["part-0010"], resume.join("part-0010.m4a"));

    // A sniffed name sticks for a resume; a restart as another format
    // removes the old copy.
    let (reader, _) = Chunks::new(&[b"\xFF\xFB\x90\x00half"], true);
    let mut held = streamed("part-0003", 0, reader);
    held.size = Some(20);
    held.validator = Some("v".into());
    drain.drain(&mut [held], &[]).await.unwrap_err();
    assert!(
        resume.join("part-0003").exists(),
        "unnamed until it is whole"
    );
    let offered = drain.prepare().unwrap();
    let mut rest = stream("part-0003", 8, b"rest of the file");
    rest.size = Some(24);
    rest.validator = Some("w".into());
    let err = drain.drain(&mut [rest], &offered).await.unwrap_err();
    assert!(err.message.contains("changed"), "{err}");
    let mut again = typed(
        "part-0003",
        FetchedFileRole::Part,
        None,
        b"\xFF\xFB\x90\x00whole file",
    );
    again.size = Some(14);
    let paths = drain.drain(&mut [again], &[]).await.unwrap().paths;
    assert_eq!(paths["part-0003"], resume.join("part-0003.mp3"));
    let offered = drain.prepare().unwrap();
    assert!(offered
        .iter()
        .any(|entry| entry.key == "part-0003" && entry.offset == 14));
    let mut whole = typed(
        "part-0003",
        FetchedFileRole::Part,
        Some("audio/flac"),
        b"fLaC",
    );
    whole.size = Some(4);
    drain.drain(&mut [whole], &offered).await.unwrap();
    assert!(
        !resume.join("part-0003.mp3").exists(),
        "the old format's copy goes"
    );
    assert!(resume.join("part-0003.flac").exists());
}

#[tokio::test]
async fn a_rename_the_manifest_missed_is_found_again() {
    let cache = tempfile::tempdir().unwrap();
    let resume = cache.path().join("resume");
    std::fs::create_dir_all(&resume).unwrap();
    // An attempt renamed `whole` to its sniffed format, then stopped before
    // recording the extension.
    std::fs::write(resume.join("whole.mp3"), b"ID3\x04").unwrap();
    std::fs::write(resume.join(MANIFEST), br#"{"files":{"whole":{"size":8}}}"#).unwrap();
    let drain = FetchDrain::new(&options(cache.path(), Some(&resume), Some(10), None));
    let offered = drain.prepare().unwrap();
    assert_eq!(
        offered,
        vec![FetchResume {
            key: "whole".into(),
            offset: 4,
            validator: None,
        }]
    );
    // Starting it over removes the renamed file, so its bytes stop counting:
    // 8 new bytes fit a budget of 10 that 4 held ones would break.
    let mut again = stream("whole", 0, b"ID3\x04abcd");
    again.size = Some(8);
    drain.drain(&mut [again], &offered).await.unwrap();
    assert_eq!(
        std::fs::read(drain.path_of("whole", Some("mp3")))
            .unwrap()
            .len(),
        8
    );
}

#[test]
fn every_named_extension_is_a_known_one() {
    use super::known_extension;
    for ext in bookclerk_plugin_abi::FETCHED_EXTENSIONS {
        assert_eq!(known_extension(ext), Some(*ext));
    }
    assert_eq!(known_extension("exe"), None);
}

/// A companion PDF whose body is `bytes`.
fn pdf(bytes: &[u8]) -> FetchedStream {
    FetchedStream {
        role: FetchedFileRole::CompanionPdf,
        ..stream("companion-pdf", 0, bytes)
    }
}

#[tokio::test]
async fn a_companion_pdf_arrives_with_the_other_files() {
    let cache = tempfile::tempdir().unwrap();
    let drain = FetchDrain::new(&options(cache.path(), None, None, None));
    drain.prepare().unwrap();
    // A producer may put a few bytes before the marker.
    let body = b"\n%PDF-1.7 map";
    let mut files = vec![stream("part-0001", 0, b"audio"), pdf(body)];
    let drained = drain.drain(&mut files, &[]).await.unwrap();
    assert!(drained.pdf_failure.is_none());
    let path = &drained.paths["companion-pdf"];
    assert_eq!(path.extension().and_then(|e| e.to_str()), Some("pdf"));
    assert_eq!(std::fs::read(path).unwrap(), body);
}

/// Makes a fresh file to drain, since draining one uses it up.
type MakeFile = fn() -> FetchedStream;

/// The audio is the fetch: a PDF that fails, is too large or is something
/// else goes, and the rest stays.
#[tokio::test]
async fn a_companion_pdf_that_fails_costs_only_itself() {
    let broken = || {
        let (reader, _) = Chunks::new(&[b"%PDF-1.7 half"], true);
        FetchedStream {
            role: FetchedFileRole::CompanionPdf,
            ..streamed("companion-pdf", 0, reader)
        }
    };
    let large = || {
        let mut file = pdf(b"%PDF-1.7 a long map of the realm");
        file.size = Some(32);
        file
    };
    let cases: [(&str, MakeFile, PluginErrorCode); 3] = [
        ("broken", broken, PluginErrorCode::Unavailable),
        ("too large", large, PluginErrorCode::LimitExceeded),
        (
            "an error page",
            || pdf(b"<html>Sign in</html>"),
            PluginErrorCode::InvalidParams,
        ),
    ];
    for (name, file, code) in cases {
        for resumable in [false, true] {
            let cache = tempfile::tempdir().unwrap();
            let resume = cache.path().join("resume");
            let drain = FetchDrain::new(&options(
                cache.path(),
                resumable.then_some(resume.as_path()),
                Some(25),
                None,
            ));
            drain.prepare().unwrap();
            // The cover after it still has the room the PDF gave back.
            let mut files = vec![
                stream("part-0001", 0, b"audio"),
                file(),
                stream("cover", 0, b"a cover of 18 bytes"),
            ];
            let drained = drain.drain(&mut files, &[]).await.unwrap();
            let failure = drained.pdf_failure.expect("the PDF failed");
            assert_eq!(failure.code, code, "{name}: {failure}");
            assert!(!drained.paths.contains_key("companion-pdf"), "{name}");
            assert_eq!(
                std::fs::read(&drained.paths["part-0001"]).unwrap(),
                b"audio",
                "{name}"
            );
            let folder = drained.paths["part-0001"].parent().unwrap();
            let kept = std::fs::read_dir(folder)
                .unwrap()
                .filter_map(|e| e.unwrap().file_name().into_string().ok())
                .filter(|f| f.starts_with("companion"))
                .count();
            assert_eq!(kept, 0, "{name}: nothing of the PDF is left");
        }
    }
}

/// An archive's audio takes the PDF's room when there is not enough beside
/// it, and leaves the PDF alone when there is.
#[tokio::test]
async fn an_expansion_takes_the_companion_pdfs_room() {
    for resumable in [false, true] {
        let cache = tempfile::tempdir().unwrap();
        let resume = cache.path().join("resume");
        let drain = FetchDrain::new(&options(
            cache.path(),
            resumable.then_some(resume.as_path()),
            Some(100),
            None,
        ));
        drain.prepare().unwrap();
        let mut files = vec![stream("part-0001", 0, &[1; 30]), pdf(b"%PDF-1.7 a map")];
        let drained = drain.drain(&mut files, &[]).await.unwrap();
        let path = &drained.paths["companion-pdf"];
        let key = std::sync::Mutex::new(Some("companion-pdf".to_string()));
        // Room for all that is asked, for less than that before a walk
        // showed it is needed, and for more than the last walk had.
        for (bytes, spent) in [(50, None), (60, None), (80, Some(40))] {
            let room = drain.room_before_pdf(bytes, spent, &key).await.unwrap();
            assert_eq!(room, Some(56), "{bytes} {spent:?}");
            assert!(path.exists() && key.lock().unwrap().is_some());
        }
        let room = drain.room_before_pdf(80, Some(56), &key).await.unwrap();
        assert_eq!(room, Some(70));
        assert!(!path.exists() && key.lock().unwrap().is_none());
        assert!(drained.paths["part-0001"].exists());
        let room = drain.room_before_pdf(140, Some(70), &key).await.unwrap();
        assert_eq!(room, Some(70));
    }
}

#[tokio::test]
async fn a_cancelled_acquire_stops_at_the_companion_pdf_too() {
    let cache = tempfile::tempdir().unwrap();
    let cancel = Arc::new(AtomicBool::new(true));
    let drain = FetchDrain::new(&options(cache.path(), None, None, Some(cancel)));
    assert!(drain.drain(&mut [pdf(b"%PDF-1.7")], &[]).await.is_err());
}

/// A retry that starts the audio over finds an earlier attempt's PDF in its
/// way: the PDF goes, whether the audio's size was declared or shows as it
/// arrives, and stays when both fit.
#[tokio::test]
async fn audio_takes_the_room_of_a_companion_pdf_held_from_before() {
    let document = b"%PDF-1.7 a map";
    let held = u64::try_from(document.len()).unwrap();
    for (declared, budget, fits) in [(true, 40, false), (false, 40, false), (true, 44, true)] {
        let cache = tempfile::tempdir().unwrap();
        let resume = cache.path().join("resume");
        let drain = FetchDrain::new(&options(
            cache.path(),
            Some(resume.as_path()),
            Some(budget),
            None,
        ));
        let sized_pdf = |start: u64| FetchedStream {
            size: Some(held),
            validator: Some("v1".into()),
            ..FetchedStream {
                role: FetchedFileRole::CompanionPdf,
                ..stream(
                    "companion-pdf",
                    start,
                    &document[usize::try_from(start).unwrap()..],
                )
            }
        };
        drain.prepare().unwrap();
        let mut first = vec![stream("part-0001", 0, b"old"), sized_pdf(0)];
        assert!(drain
            .drain(&mut first, &[])
            .await
            .unwrap()
            .pdf_failure
            .is_none());

        let resume = drain.prepare().unwrap();
        let mut audio = stream("part-0001", 0, &[1; 30]);
        audio.size = declared.then_some(30);
        let mut files = vec![audio, sized_pdf(held)];
        let drained = drain.drain(&mut files, &resume).await.unwrap();
        let case = format!("declared {declared}, budget {budget}");
        assert_eq!(drained.pdf_failure.is_none(), fits, "{case}");
        assert_eq!(drained.paths.contains_key("companion-pdf"), fits, "{case}");
        assert_eq!(drained.received, 30, "{case}");
        assert_eq!(drain.held_bytes(), if fits { 44 } else { 30 }, "{case}");
    }
}

/// What a resumed PDF held does not hide the audio that arrived once the PDF
/// is discarded.
#[tokio::test]
async fn a_discarded_resumed_pdf_is_not_taken_off_what_arrived() {
    let cache = tempfile::tempdir().unwrap();
    let resume = cache.path().join("resume");
    let drain = FetchDrain::new(&options(cache.path(), Some(resume.as_path()), None, None));
    drain.prepare().unwrap();
    let (reader, _) = Chunks::new(&[b"%PDF-1.7 a map"], true);
    let held = |start: u64, reader| FetchedStream {
        role: FetchedFileRole::CompanionPdf,
        validator: Some("v1".into()),
        size: Some(40),
        ..streamed("companion-pdf", start, reader)
    };
    std::fs::write(resume.join("companion-pdf.pdf"), b"%PDF-1.7 a map").unwrap();
    let mut manifest = super::Manifest::default();
    manifest.files.insert(
        "companion-pdf".into(),
        super::Held {
            validator: Some("v1".into()),
            size: Some(40),
            ext: Some("pdf".into()),
        },
    );
    drain.write_manifest(&manifest).unwrap();
    let offered = drain.prepare().unwrap();
    let mut files = vec![stream("part-0001", 0, &[1; 10]), held(14, reader)];
    let drained = drain.drain(&mut files, &offered).await.unwrap();
    assert!(drained.pdf_failure.is_some());
    assert_eq!(drained.received, 10);
}

/// The audio is complete and waits for the PDF, so a store that stops
/// sending is given up on.
#[tokio::test(start_paused = true)]
async fn a_companion_pdf_that_stalls_is_given_up() {
    let cache = tempfile::tempdir().unwrap();
    let drain = FetchDrain::new(&options(cache.path(), None, None, None));
    drain.prepare().unwrap();
    let (reader, _open) = tokio::io::duplex(8);
    let stalled = FetchedStream {
        body: FetchBody::reader(Box::pin(reader)),
        ..pdf(b"")
    };
    let mut files = vec![stream("part-0001", 0, b"audio"), stalled];
    let drained = drain.drain(&mut files, &[]).await.unwrap();
    let failure = drained.pdf_failure.expect("given up");
    assert_eq!(failure.code, PluginErrorCode::Unavailable, "{failure}");
    assert!(drained.paths["part-0001"].exists());
}
