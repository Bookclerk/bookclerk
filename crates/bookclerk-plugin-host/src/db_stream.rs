//! Open database streams on the host side.
//!
//! [`PluginSession::db_open_streamed_request`](crate::PluginSession::db_open_streamed_request)
//! answers with a [`DbStream`] as soon as the adapter has opened its reply.
//! The rows have not crossed yet: the stream pulls them from the guest only
//! as its reader asks, a window at a time, so a reader of any size of result
//! holds about one window, and a slow reader slows the guest's producer
//! rather than filling host memory.
//!
//! A stream holds one of its vat's stream slots ([`crate::vat_admission`])
//! until it is dropped, and no call lane, so open streams never keep other
//! calls from the guest. A frame wider than a window (one row with a large
//! value) is charged to the vat's wide-frame budget as soon as its header
//! arrives, and the rest of it is pulled only once the charge is held, so
//! streams of large values wait for one another instead of adding up in host
//! memory. Once the frame is in, the stream keeps only what its row still
//! takes, so a plugin can read one such stream inside its loop over
//! another. Its life is bounded by the request's deadline, the
//! caller's cancel flag and the session's authority fence: past any of them
//! a read fails, a pending one included, and the source is dropped, which
//! cancels the guest's producer through the released `ByteSource`. A request
//! without a deadline is held to
//! [`DB_STREAM_MAX_LIFE`](bookclerk_plugin_abi::DB_STREAM_MAX_LIFE).

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll};

use bookclerk_plugin_abi::{
    ExecuteFrameMeter, ExecuteFrames, ExecuteStream, ExecuteStreamBody, ExecuteStreamLimits,
    DB_STREAM_WINDOW_BYTES,
};
use tokio::io::{AsyncRead, ReadBuf};

use crate::vat_admission::{StreamSlots, WideFrameWait};
use crate::PluginError;

/// One open streamed reply from a database adapter.
pub struct DbStream {
    /// The adapter's frames, behind a reader that holds the stream slots
    /// and checks the cancel flag and fence on every read.
    stream: ExecuteStream,
    /// The budget the frames are held to.
    limits: ExecuteStreamLimits,
    /// The stream's deadline in Unix milliseconds: the request's, or
    /// `DB_STREAM_MAX_LIFE` from opening when it set none.
    deadline_unix_ms: u64,
}

impl std::fmt::Debug for DbStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DbStream")
            .field("limits", &self.limits)
            .field("deadline_unix_ms", &self.deadline_unix_ms)
            .finish_non_exhaustive()
    }
}

impl DbStream {
    /// Wraps an opened `stream` with the slots, flags and deadline that
    /// bound it.
    pub(crate) fn new(
        stream: ExecuteStream,
        limits: ExecuteStreamLimits,
        deadline_unix_ms: u64,
        slots: StreamSlots,
        cancel: Arc<AtomicBool>,
        fence: Arc<AtomicBool>,
    ) -> Self {
        let deadline_unix_ms = bookclerk_plugin_abi::stream_deadline_unix_ms(deadline_unix_ms);
        let stream = match stream.into_body() {
            // Inline frames are already in memory and never reach the guest
            // again, so the slot is free at once.
            ExecuteStreamBody::Inline(bytes) => ExecuteStream::inline(bytes),
            ExecuteStreamBody::Reader(inner) => ExecuteStream::reader(Box::pin(Bounded {
                inner,
                slots,
                meter: ExecuteFrameMeter::new(limits),
                widening: None,
                cancel,
                fence,
                deadline_unix_ms,
                recheck: None,
            })),
        };
        Self {
            stream,
            limits,
            deadline_unix_ms,
        }
    }

    /// The budget the frames are held to.
    #[must_use]
    pub fn limits(&self) -> ExecuteStreamLimits {
        self.limits
    }

    /// Reads the reply frame by frame (see [`ExecuteFrames`]), rows handed
    /// out once as they arrive, until the deadline.
    #[must_use]
    pub fn frames(self) -> ExecuteFrames {
        self.stream
            .frames(self.limits)
            .with_deadline(self.deadline_unix_ms)
    }

    /// The reply as validated frames to relay onward (to a plugin's
    /// `GuestDatabase.executeStreamed`): only whole frames the decoder
    /// accepted, and an `Err` frame in place of whatever breaks, a passed
    /// deadline included (the source is dropped then, as by [`Self::frames`]).
    #[must_use]
    pub fn validated(self) -> ExecuteStream {
        self.stream.validated(self.limits)
    }

    /// Reads the whole reply into memory, for a caller that needs every
    /// row at once.
    ///
    /// # Errors
    ///
    /// The adapter's error, a budget overrun, a decode failure, a broken or
    /// truncated stream, cancellation, the fence, or a passed deadline.
    pub async fn collect(self) -> crate::Result<bookclerk_plugin_sdk::ExecuteReply> {
        self.frames().collect().await.map_err(map_abi_error)
    }
}

/// Maps an ABI error from a stream to the host error, keeping its code.
fn map_abi_error(err: bookclerk_plugin_abi::PluginError) -> PluginError {
    crate::rpc_session::map_abi(err)
}

/// A stream reader that keeps its vat's stream slots and stops at the
/// caller's cancel flag, the session's fence or the stream's deadline.
struct Bounded {
    /// The adapter's frames.
    inner: Pin<Box<dyn AsyncRead + Send>>,
    /// Held until the reader is dropped.
    slots: StreamSlots,
    /// Finds the length of each frame as it arrives.
    meter: ExecuteFrameMeter,
    /// The wait for the charge of a wide frame whose header has arrived;
    /// nothing more is read until it is held.
    widening: Option<WideFrameWait>,
    /// The caller's cancel flag.
    cancel: Arc<AtomicBool>,
    /// The session's authority fence.
    fence: Arc<AtomicBool>,
    /// The stream's deadline in Unix milliseconds, after which a read fails
    /// with `deadline_exceeded`.
    deadline_unix_ms: u64,
    /// Wakes a pending read to look at the flags again, which nothing else
    /// signals.
    recheck: Option<Pin<Box<tokio::time::Sleep>>>,
}

/// Milliseconds since the Unix epoch.
fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// How often a pending read looks at the cancel flag, the fence and the
/// deadline.
const FLAG_RECHECK: std::time::Duration = std::time::Duration::from_millis(20);

impl Bounded {
    /// Lowers the charge once the wide frame it was taken for is in.
    fn settle(&mut self) {
        let reading_wide = self
            .meter
            .open_frame()
            .is_some_and(|len| len > u64::from(DB_STREAM_WINDOW_BYTES));
        if self.widening.is_none() && !reading_wide {
            self.slots.settle();
        }
    }

    /// Stays pending, but wakes the read again within [`FLAG_RECHECK`] so
    /// it looks at the flags and the deadline.
    fn pending(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let recheck = self
            .recheck
            .get_or_insert_with(|| Box::pin(tokio::time::sleep(FLAG_RECHECK)));
        if recheck.as_mut().poll(cx).is_ready() {
            // Polled again at once: the flags are read first, then a fresh
            // timer is armed while the read stays pending.
            self.recheck = None;
            cx.waker().wake_by_ref();
        }
        Poll::Pending
    }
}

impl AsyncRead for Bounded {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.fence.load(Ordering::SeqCst) {
            return Poll::Ready(Err(std::io::Error::other(
                bookclerk_plugin_abi::PluginError::cancelled("fence lost"),
            )));
        }
        if self.cancel.load(Ordering::SeqCst) {
            return Poll::Ready(Err(std::io::Error::other(
                bookclerk_plugin_abi::PluginError::cancelled("rpc cancelled"),
            )));
        }
        if now_unix_ms() >= self.deadline_unix_ms {
            return Poll::Ready(Err(std::io::Error::other(
                bookclerk_plugin_abi::PluginError::deadline_exceeded(
                    "the streamed reply was not read before its deadline",
                ),
            )));
        }
        if let Some(widening) = self.widening.as_mut() {
            match widening.as_mut().poll(cx) {
                Poll::Pending => return self.pending(cx),
                Poll::Ready(Ok(charge)) => {
                    self.widening = None;
                    self.slots.hold(charge);
                    self.settle();
                }
                Poll::Ready(Err(err)) => {
                    self.widening = None;
                    return Poll::Ready(Err(std::io::Error::other(
                        crate::rpc_session::host_err_to_abi(err),
                    )));
                }
            }
        }
        let before = buf.filled().len();
        match self.inner.as_mut().poll_read(cx, buf) {
            Poll::Pending => self.pending(cx),
            Poll::Ready(result) => {
                self.recheck = None;
                let read = buf.filled().get(before..).unwrap_or_default();
                if let Some(frame_len) = self.meter.push(read) {
                    self.widening = self.slots.widen(frame_len);
                }
                self.settle();
                Poll::Ready(result)
            }
        }
    }
}

#[cfg(test)]
#[path = "db_stream_tests.rs"]
mod tests;
