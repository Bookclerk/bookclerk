//! Shared oracle for the `sized_body` fuzz target and the
//! `bookclerk-storage` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A storage plugin gives an object's size and streams its body. The
//! invariant, checked against an independent statement of the rules: the
//! body comes back whole exactly when it is as long as the size says and
//! within the limit, a size over the limit reads nothing, and no read takes
//! more than one byte past the limit.
//!
//! Input: flags (bit 0: the read fails at the end of the body, bit 1: the
//! body stalls before each piece, bit 2: the limit counts down from
//! `u64::MAX`), the piece length less one, the limit (`u16`,
//! little-endian), the size (`u64`, little-endian), then the body.

use std::future::Future;
use std::pin::{pin, Pin};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use bookclerk_storage::{read_sized_body, StorageError};
use tokio::io::{AsyncRead, ReadBuf};

/// Bytes before the body.
const HEADER_BYTES: usize = 12;

/// A body as a storage plugin streams it.
struct Body {
    /// The bytes it holds.
    bytes: Vec<u8>,
    /// The most bytes one read gives.
    piece: usize,
    /// Whether the read after the last byte fails.
    fails: bool,
    /// Whether every read stalls once before it answers.
    stalls: bool,
    /// Whether the current read has stalled already.
    stalled: bool,
    /// Bytes read so far, shared with the check.
    taken: Arc<AtomicUsize>,
}

impl AsyncRead for Body {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.stalls && !self.stalled {
            self.stalled = true;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        self.stalled = false;
        let from = self.taken.load(Ordering::Relaxed);
        let len = (self.bytes.len() - from)
            .min(self.piece)
            .min(buf.remaining());
        if len == 0 && self.fails {
            return Poll::Ready(Err(std::io::Error::other("the body broke off")));
        }
        buf.put_slice(&self.bytes[from..from + len]);
        self.taken.store(from + len, Ordering::Relaxed);
        Poll::Ready(Ok(()))
    }
}

/// What a read must answer.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    /// The whole body.
    Whole,
    /// `PayloadTooLarge`.
    TooLarge,
    /// `Integrity`.
    WrongSize,
    /// `Io`.
    Broken,
}

/// The rules, from the numbers alone.
fn expected(body: u64, size: u64, limit: u64, fails: bool) -> Answer {
    if size > limit || body > limit {
        Answer::TooLarge
    } else if fails {
        Answer::Broken
    } else if body == size {
        Answer::Whole
    } else {
        Answer::WrongSize
    }
}

/// Runs a future whose only waits are the body's own stalls.
fn run<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
    }
}

/// Reads one body and checks the answer against the rules.
///
/// # Panics
///
/// Panics when the read breaks one, which is the finding.
pub fn check(data: &[u8]) {
    let Some((header, bytes)) = data.split_first_chunk::<HEADER_BYTES>() else {
        return;
    };
    let [flags, piece, limit_low, limit_high, size @ ..] = *header;
    let limit = u64::from(u16::from_le_bytes([limit_low, limit_high]));
    let limit = if flags & 4 == 0 {
        limit
    } else {
        u64::MAX - limit
    };
    let size = u64::from_le_bytes(size);
    let fails = flags & 1 != 0;
    let taken = Arc::new(AtomicUsize::new(0));
    let body = Body {
        bytes: bytes.to_vec(),
        piece: usize::from(piece) + 1,
        fails,
        stalls: flags & 2 != 0,
        stalled: false,
        taken: Arc::clone(&taken),
    };
    let answer = match run(read_sized_body(Box::pin(body), size, limit)) {
        Ok(read) => {
            assert!(read == bytes, "the body changed on the way");
            Answer::Whole
        }
        Err(StorageError::PayloadTooLarge(_)) => Answer::TooLarge,
        Err(StorageError::Integrity(_)) => Answer::WrongSize,
        Err(StorageError::Io(_)) => Answer::Broken,
        Err(other) => panic!("unexpected error: {other:?}"),
    };
    let len = u64::try_from(bytes.len()).expect("an input's length");
    assert_eq!(
        answer,
        expected(len, size, limit, fails),
        "a body of {len} bytes, size {size}, limit {limit}"
    );
    let taken = u64::try_from(taken.load(Ordering::Relaxed)).expect("a length");
    if size > limit {
        assert_eq!(taken, 0, "a size over the limit reads nothing");
    }
    assert!(
        taken <= limit.saturating_add(1),
        "{taken} bytes taken under a limit of {limit}"
    );
}
