//! Incremental streamed execute replies.
//!
//! [`crate::db_stream`] defines the frames of an `executeStreamed` reply.
//! This module moves them without holding a whole reply at either end:
//!
//! - [`execute_stream_channel`] gives an adapter an [`ExecuteStreamWriter`]
//!   that sends frames as the engine produces rows, through a channel of
//!   [`DB_STREAM_BUFFERED_FRAMES`] frames. A slow reader makes the writer
//!   wait (backpressure), and a reader that goes away makes every later
//!   send fail, so the producer stops and releases what it holds.
//! - [`ExecuteFrames`] hands a receiver the frames one at a time as they
//!   arrive, rows included, under the session's budget and, optionally, a
//!   deadline that bounds the stream's whole life.
//! - [`ExecuteStreamRelay`] (and [`ExecuteStream::validated`]) forwards a
//!   stream from an untrusted producer frame by frame, passing on only
//!   frames the decoder accepted and ending a broken stream with one `Err`
//!   frame, so whoever reads the relayed bytes never sees a partial frame
//!   or a frame out of sequence.
//!
//! Every reader here runs the same sans-IO [`ExecuteStreamDecoder`] as the
//! fuzz target, so validation does not depend on how the bytes are split.

use std::collections::VecDeque;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};
use tokio::sync::mpsc;

use crate::db_execute::{DbColumn, DbRow, DbTiming, ExecuteReply};
use crate::db_rpc::encoded_execute_stream_frame_bytes;
use crate::db_stream::{
    encode_execute_stream_error, encode_rows_frames, encode_rows_group, release_wide_buffer,
    rows_frame_groups, ExecuteStream, ExecuteStreamBody, ExecuteStreamDecoder, ExecuteStreamFrame,
    ExecuteStreamLimits,
};
use crate::error::{PluginError, Result};
use crate::limits::MAX_SCALAR_BYTES;

/// Window, in bytes, a receiver pulls a database stream in: one scalar.
///
/// Smaller than the general stream window so each open database stream
/// holds little memory in flight; a frame is about
/// [`crate::db_stream::STREAM_FRAME_TARGET_BYTES`], so one window usually
/// carries a few frames.
pub const DB_STREAM_WINDOW_BYTES: u32 = MAX_SCALAR_BYTES;

/// Frames an [`ExecuteStreamWriter`] may have sent that the reader has not
/// taken yet. Past it the writer waits, which is the backpressure a slow
/// reader puts on the producer.
pub const DB_STREAM_BUFFERED_FRAMES: usize = 4;

/// Longest an open stream lives when its request set no deadline, so a
/// reader that holds a stream without reading cannot keep an adapter's
/// transaction, lane or buffer, or a host's stream slot, forever.
pub const DB_STREAM_MAX_LIFE: std::time::Duration = std::time::Duration::from_secs(15 * 60);

/// The deadline a stream opened now is held to: the request's own
/// `deadline_unix_ms`, or [`DB_STREAM_MAX_LIFE`] from now when it set none
/// (`0`) or a later one.
#[must_use]
pub fn stream_deadline_unix_ms(deadline_unix_ms: u64) -> u64 {
    let max_life = u64::try_from(DB_STREAM_MAX_LIFE.as_millis()).unwrap_or(u64::MAX);
    let cap = now_unix_ms().saturating_add(max_life);
    if deadline_unix_ms == 0 {
        cap
    } else {
        deadline_unix_ms.min(cap)
    }
}

/// Milliseconds since the Unix epoch.
fn now_unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Time left until `deadline_unix_ms` (zero once it has passed).
fn millis_until(deadline_unix_ms: u64) -> std::time::Duration {
    std::time::Duration::from_millis(deadline_unix_ms.saturating_sub(now_unix_ms()))
}

/// The error a send reports once the reader has gone away.
fn reader_gone() -> PluginError {
    PluginError::cancelled("the streamed reply's reader went away")
}

/// A frame slot the writer fills when it fails, read after every frame
/// already in the channel.
type Trailer = Arc<Mutex<Option<Vec<u8>>>>;

/// A bounded channel for one streamed reply: the producer half and the
/// [`ExecuteStream`] its reader takes.
///
/// # Returns
///
/// The writer the adapter sends frames through and the stream it answers
/// `executeStreamed` with.
#[must_use]
pub fn execute_stream_channel() -> (ExecuteStreamWriter, ExecuteStream) {
    let (tx, rx) = mpsc::channel(DB_STREAM_BUFFERED_FRAMES);
    let trailer: Trailer = Arc::new(Mutex::new(None));
    let reader = ChannelFrames {
        rx,
        trailer: Arc::clone(&trailer),
        buf: Vec::new(),
        pos: 0,
        drained: false,
    };
    (
        ExecuteStreamWriter { tx, trailer },
        ExecuteStream::reader(Box::pin(reader)),
    )
}

/// The producer half of [`execute_stream_channel`].
///
/// Frames go out in the order of the calls: [`Self::head`], then for each
/// statement [`Self::statement`] and its [`Self::rows`], then [`Self::end`]
/// once the batch committed, or [`Self::fail`] at any point. Each call
/// waits while the reader is [`DB_STREAM_BUFFERED_FRAMES`] frames behind and
/// fails with `cancelled` once the reader has gone away. Dropping the
/// writer without `end` or `fail` ends the stream without a final frame,
/// which the reader reports as `unavailable`.
#[derive(Debug)]
pub struct ExecuteStreamWriter {
    /// Encoded frames to the reader.
    tx: mpsc::Sender<Vec<u8>>,
    /// Where [`Self::fail`] leaves its `Err` frame.
    trailer: Trailer,
}

impl ExecuteStreamWriter {
    /// Sends one encoded frame.
    ///
    /// # Errors
    ///
    /// `cancelled` when the reader has gone away.
    async fn send(&self, frame: Vec<u8>) -> Result<()> {
        self.tx.send(frame).await.map_err(|_| reader_gone())
    }

    /// Sends the `Head` frame.
    ///
    /// # Arguments
    ///
    /// * `operation_id` - Echo of the request `operationId`.
    /// * `statement_count` - Statements the reply will carry.
    ///
    /// # Errors
    ///
    /// `cancelled` when the reader has gone away, or the frame's encoding
    /// error.
    pub async fn head(&self, operation_id: &str, statement_count: u32) -> Result<()> {
        self.send(encoded_execute_stream_frame_bytes(
            &ExecuteStreamFrame::Head {
                operation_id: operation_id.to_string(),
                statement_count,
            },
        )?)
        .await
    }

    /// Sends the `Statement` frame that opens statement `index`.
    ///
    /// # Arguments
    ///
    /// * `index` - Request statement index, `0`-based.
    /// * `columns` - The statement's result columns.
    /// * `rows_affected` - Rows a mutation changed (`0` for a read).
    ///
    /// # Errors
    ///
    /// `cancelled` when the reader has gone away, or the frame's encoding
    /// error.
    pub async fn statement(
        &self,
        index: u32,
        columns: &[DbColumn],
        rows_affected: u64,
    ) -> Result<()> {
        self.send(encoded_execute_stream_frame_bytes(
            &ExecuteStreamFrame::Statement {
                index,
                columns: columns.to_vec(),
                rows_affected,
            },
        )?)
        .await
    }

    /// Sends `rows` of the open statement as one or more `Rows` frames.
    ///
    /// # Returns
    ///
    /// The encoded bytes sent, for the producer's budget.
    ///
    /// # Errors
    ///
    /// `cancelled` when the reader has gone away, or an encoding error (a
    /// TEXT cell carrying U+0000).
    pub async fn rows(&self, rows: &[DbRow]) -> Result<u64> {
        // One group at a time, so a stalled reader holds back one group's
        // frames, not the statement's.
        let mut sent = 0u64;
        for group in rows_frame_groups(rows) {
            for frame in encode_rows_group(&rows[group])? {
                sent = sent.saturating_add(u64::try_from(frame.len()).unwrap_or(u64::MAX));
                self.send(frame).await?;
            }
        }
        Ok(sent)
    }

    /// Encodes `rows` as the `Rows` frames [`Self::send_rows`] sends, so a
    /// producer can check their size against its budget before any of them
    /// leaves.
    ///
    /// # Errors
    ///
    /// An encoding error (a TEXT cell carrying U+0000).
    pub fn encode_rows(rows: &[DbRow]) -> Result<EncodedRows> {
        let frames = encode_rows_frames(rows)?;
        let bytes = frames.iter().fold(0u64, |sum, frame| {
            sum.saturating_add(u64::try_from(frame.len()).unwrap_or(u64::MAX))
        });
        Ok(EncodedRows { frames, bytes })
    }

    /// Sends rows [`Self::encode_rows`] encoded, in order.
    ///
    /// # Returns
    ///
    /// The encoded bytes sent.
    ///
    /// # Errors
    ///
    /// `cancelled` when the reader has gone away.
    pub async fn send_rows(&self, rows: EncodedRows) -> Result<u64> {
        for frame in rows.frames {
            self.send(frame).await?;
        }
        Ok(rows.bytes)
    }

    /// Sends the final `End` frame: the batch committed.
    ///
    /// # Errors
    ///
    /// `cancelled` when the reader has gone away, or the frame's encoding
    /// error.
    pub async fn end(self, timing: &DbTiming) -> Result<()> {
        self.send_end(timing).await
    }

    /// Sends the `End` frame without giving up the writer.
    ///
    /// # Errors
    ///
    /// As [`Self::end`].
    async fn send_end(&self, timing: &DbTiming) -> Result<()> {
        self.send(encoded_execute_stream_frame_bytes(
            &ExecuteStreamFrame::End(timing.clone()),
        )?)
        .await
    }

    /// [`Self::end`], unless the reader leaves no room for the frame before
    /// `deadline`: the stream then ends with `deadline_exceeded` instead,
    /// after the frames already sent.
    ///
    /// # Arguments
    ///
    /// * `timing` - The batch's timing.
    /// * `deadline` - When the reader must have room for the frame.
    pub async fn end_by(self, timing: &DbTiming, deadline: tokio::time::Instant) {
        match tokio::time::timeout_at(deadline, self.send_end(timing)).await {
            Ok(_) => {}
            Err(_) => self.fail(&PluginError::deadline_exceeded(
                "the reader did not take the streamed reply's last frame before the deadline",
            )),
        }
    }

    /// Frames a whole `reply` (head, statements, rows, end), as an adapter
    /// does with a reply it had to finish before answering, such as a
    /// batch that writes.
    ///
    /// # Errors
    ///
    /// As [`Self::rows`].
    pub async fn reply(self, reply: &ExecuteReply) -> Result<()> {
        self.send_reply(reply).await
    }

    /// [`Self::reply`], unless the reader does not take every frame before
    /// `deadline`: the stream then ends with `deadline_exceeded` after the
    /// frames already sent.
    ///
    /// # Arguments
    ///
    /// * `reply` - The finished reply.
    /// * `deadline` - When the reader must have taken the last frame.
    pub async fn reply_by(self, reply: &ExecuteReply, deadline: tokio::time::Instant) {
        match tokio::time::timeout_at(deadline, self.send_reply(reply)).await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => self.fail(&err),
            Err(_) => self.fail(&PluginError::deadline_exceeded(
                "the reader did not take the streamed reply before the deadline",
            )),
        }
    }

    /// Frames a whole `reply` without giving up the writer.
    ///
    /// # Errors
    ///
    /// As [`Self::reply`].
    async fn send_reply(&self, reply: &ExecuteReply) -> Result<()> {
        let count = u32::try_from(reply.statements.len()).map_err(|_| {
            PluginError::internal("execute reply has more than u32::MAX statements")
        })?;
        self.head(&reply.operation_id, count).await?;
        for (index, stmt) in reply.statements.iter().enumerate() {
            let index = u32::try_from(index)
                .map_err(|_| PluginError::internal("statement index exceeds u32"))?;
            self.statement(index, &stmt.columns, stmt.rows_affected)
                .await?;
            self.rows(&stmt.rows).await?;
        }
        self.send_end(&reply.timing).await
    }

    /// Ends the stream with an `Err` frame carrying `err`, after every frame
    /// already sent. Never waits, so a producer can always fail, even while
    /// a slow reader has the channel full.
    pub fn fail(self, err: &PluginError) {
        let frame = encode_execute_stream_error(err).unwrap_or_else(|_| {
            encode_execute_stream_error(&PluginError::internal(
                "the streamed reply failed with an error that does not encode",
            ))
            .unwrap_or_default()
        });
        match self.trailer.lock() {
            Ok(mut slot) => *slot = Some(frame),
            Err(poisoned) => *poisoned.into_inner() = Some(frame),
        }
    }

    /// True once the reader has gone away.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }

    /// Resolves once the reader has gone away, so a producer waiting on the
    /// engine can stop without waiting for its next send.
    pub async fn closed(&self) {
        self.tx.closed().await;
    }
}

/// `Rows` frames encoded by [`ExecuteStreamWriter::encode_rows`], not sent
/// yet.
#[derive(Debug)]
pub struct EncodedRows {
    /// The frames, in order.
    frames: Vec<Vec<u8>>,
    /// Their total encoded size.
    bytes: u64,
}

impl EncodedRows {
    /// Total encoded bytes of the frames.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

/// The reader half of [`execute_stream_channel`]: frames as they are sent,
/// then the writer's `Err` frame when it failed.
struct ChannelFrames {
    /// Frames from the writer.
    rx: mpsc::Receiver<Vec<u8>>,
    /// The writer's `Err` frame, read once the channel is drained.
    trailer: Trailer,
    /// Bytes of the frame being read.
    buf: Vec<u8>,
    /// How much of `buf` has been read.
    pos: usize,
    /// The channel is closed and the trailer taken.
    drained: bool,
}

impl ChannelFrames {
    /// The writer's `Err` frame, once.
    fn take_trailer(&self) -> Option<Vec<u8>> {
        match self.trailer.lock() {
            Ok(mut slot) => slot.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        }
    }
}

impl AsyncRead for ChannelFrames {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        // Each read hands over every frame already waiting that fits, not
        // just one: a receiver across the RPC pulls once per read, so one
        // frame per read cost a round trip per frame.
        let mut copied = false;
        loop {
            if self.pos < self.buf.len() {
                let n = (self.buf.len() - self.pos).min(buf.remaining());
                let start = self.pos;
                buf.put_slice(&self.buf[start..start + n]);
                self.pos += n;
                copied = true;
                if buf.remaining() == 0 || self.pos < self.buf.len() {
                    return Poll::Ready(Ok(()));
                }
                continue;
            }
            if self.drained {
                return Poll::Ready(Ok(()));
            }
            match self.rx.poll_recv(cx) {
                Poll::Pending if copied => return Poll::Ready(Ok(())),
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(frame)) => {
                    self.buf = frame;
                    self.pos = 0;
                }
                Poll::Ready(None) => {
                    self.drained = true;
                    self.buf = self.take_trailer().unwrap_or_default();
                    self.pos = 0;
                }
            }
        }
    }
}

/// The plugin error an I/O error from a stream reader carries, or
/// `unavailable` naming it.
fn read_failure(err: &std::io::Error) -> PluginError {
    err.get_ref()
        .and_then(|inner| inner.downcast_ref::<PluginError>())
        .cloned()
        .unwrap_or_else(|| PluginError::unavailable(format!("streamed reply read failed: {err}")))
}

/// Read buffer, in bytes, a receiver fills from a stream reader.
const READ_CHUNK_BYTES: usize = 64 * 1024;

/// A streamed reply read one frame at a time, as it arrives.
///
/// Rows are handed out once and not kept, so a reader walks a result of
/// any size within the session budget while holding about one window.
/// After the final frame, or after the first error, [`Self::next`]
/// returns `None`.
pub struct ExecuteFrames {
    /// Where the bytes come from; `None` once read to the end.
    body: Option<ExecuteStreamBody>,
    /// The sans-IO decoder, in streaming mode.
    decoder: ExecuteStreamDecoder,
    /// Frames decoded but not handed out yet.
    pending: VecDeque<ExecuteStreamFrame>,
    /// Read buffer.
    chunk: Vec<u8>,
    /// Unix milliseconds after which a read fails with `deadline_exceeded`
    /// (`0` = none).
    deadline_unix_ms: u64,
    /// The stream has ended (a final frame, an error, or the end of input).
    done: bool,
}

impl std::fmt::Debug for ExecuteFrames {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExecuteFrames")
            .field("pending", &self.pending.len())
            .field("deadline_unix_ms", &self.deadline_unix_ms)
            .field("done", &self.done)
            .finish_non_exhaustive()
    }
}

impl ExecuteFrames {
    /// Reads `stream` frame by frame under `limits`.
    #[must_use]
    pub fn new(stream: ExecuteStream, limits: ExecuteStreamLimits) -> Self {
        Self {
            body: Some(stream.into_body()),
            decoder: ExecuteStreamDecoder::streaming(limits),
            pending: VecDeque::new(),
            chunk: Vec::new(),
            deadline_unix_ms: 0,
            done: false,
        }
    }

    /// Bounds the stream's life: a read still waiting at `deadline_unix_ms`
    /// fails with `deadline_exceeded` and drops the source, which cancels
    /// the producer (`0` = no deadline).
    #[must_use]
    pub fn with_deadline(mut self, deadline_unix_ms: u64) -> Self {
        self.deadline_unix_ms = deadline_unix_ms;
        self
    }

    /// Ends the stream with `err`: the source is dropped, which cancels the
    /// producer.
    fn stop(&mut self, err: PluginError) -> Option<Result<ExecuteStreamFrame>> {
        self.done = true;
        self.body = None;
        self.pending.clear();
        Some(Err(err))
    }

    /// Checks nothing follows the final frame: an error the decoder queued
    /// behind it, or bytes the source sends before it ends (read under the
    /// deadline), fail the reply, whatever the chunk boundaries.
    ///
    /// # Errors
    ///
    /// The queued decoder error, a read failure, a passed deadline, or the
    /// decoder's refusal of bytes after the final frame.
    async fn confirm_eof(&mut self) -> Result<()> {
        if let Some(err) = self.pending.drain(..).find_map(|frame| match frame {
            ExecuteStreamFrame::Err(err) => Some(err),
            _ => None,
        }) {
            return Err(err);
        }
        loop {
            let Some(ExecuteStreamBody::Reader(reader)) = self.body.as_mut() else {
                return Ok(());
            };
            if self.chunk.is_empty() {
                self.chunk = vec![0u8; READ_CHUNK_BYTES];
            }
            let read = reader.read(&mut self.chunk);
            let read = if self.deadline_unix_ms == 0 {
                read.await
            } else {
                tokio::time::timeout(millis_until(self.deadline_unix_ms), read)
                    .await
                    .map_err(|_| {
                        PluginError::deadline_exceeded(
                            "the streamed reply did not end before its deadline",
                        )
                    })?
            };
            match read {
                Err(err) => return Err(read_failure(&err)),
                Ok(0) => {
                    self.body = None;
                    return Ok(());
                }
                Ok(n) => {
                    let mut out = Vec::new();
                    self.decoder.push_frames(&self.chunk[..n], &mut out)?;
                    if !out.is_empty() {
                        return Err(PluginError::invalid_params(
                            "streamed reply carries a frame after its final frame",
                        ));
                    }
                }
            }
        }
    }

    /// The next frame.
    ///
    /// An adapter's `Err` frame is returned as `Some(Err(..))`, like a
    /// decode failure, a budget overrun, a read failure, a stream that
    /// ends before its final frame and a passed deadline.
    ///
    /// # Returns
    ///
    /// `None` after the `End` frame or the first error.
    pub async fn next(&mut self) -> Option<Result<ExecuteStreamFrame>> {
        loop {
            if !self.done && self.deadline_unix_ms != 0 && now_unix_ms() >= self.deadline_unix_ms {
                return self.stop(PluginError::deadline_exceeded(
                    "the streamed reply was not read before its deadline",
                ));
            }
            if let Some(frame) = self.pending.pop_front() {
                return match frame {
                    ExecuteStreamFrame::Err(err) => self.stop(err),
                    ExecuteStreamFrame::End(_) => match self.confirm_eof().await {
                        Ok(()) => {
                            self.done = true;
                            self.body = None;
                            Some(Ok(frame))
                        }
                        Err(err) => self.stop(err),
                    },
                    other => Some(Ok(other)),
                };
            }
            if self.done {
                return None;
            }
            let read = match self.body.as_mut() {
                None => Ok(0),
                Some(ExecuteStreamBody::Inline(bytes)) => {
                    let bytes = std::mem::take(bytes);
                    self.body = None;
                    let mut out = Vec::new();
                    if let Err(err) = self.decoder.push_frames(&bytes, &mut out) {
                        self.pending.extend(out);
                        self.pending.push_back(ExecuteStreamFrame::Err(err));
                    } else {
                        self.pending.extend(out);
                    }
                    continue;
                }
                Some(ExecuteStreamBody::Reader(reader)) => {
                    if self.chunk.is_empty() {
                        self.chunk = vec![0u8; READ_CHUNK_BYTES];
                    }
                    let read = reader.read(&mut self.chunk);
                    if self.deadline_unix_ms == 0 {
                        read.await
                    } else {
                        let left = millis_until(self.deadline_unix_ms);
                        match tokio::time::timeout(left, read).await {
                            Ok(read) => read,
                            Err(_) => {
                                return self.stop(PluginError::deadline_exceeded(
                                    "the streamed reply was not read before its deadline",
                                ));
                            }
                        }
                    }
                }
            };
            match read {
                Err(err) => return self.stop(read_failure(&err)),
                Ok(0) => {
                    self.body = None;
                    if !self.decoder.is_finished() {
                        return self.stop(PluginError::unavailable(
                            "streamed reply ended before its final frame",
                        ));
                    }
                    self.done = true;
                }
                Ok(n) => {
                    let mut out = Vec::new();
                    let pushed = self.decoder.push_frames(&self.chunk[..n], &mut out);
                    self.pending.extend(out);
                    if let Err(err) = pushed {
                        self.pending.push_back(ExecuteStreamFrame::Err(err));
                    }
                }
            }
        }
    }

    /// Reads to the end and reassembles the reply, keeping every row (for
    /// callers that need the whole result).
    ///
    /// # Errors
    ///
    /// The first error [`Self::next`] returns.
    pub async fn collect(mut self) -> Result<ExecuteReply> {
        let mut reply: Option<ExecuteReply> = None;
        while let Some(frame) = self.next().await {
            match frame? {
                ExecuteStreamFrame::Head { operation_id, .. } => {
                    reply = Some(ExecuteReply {
                        operation_id,
                        statements: Vec::new(),
                        timing: DbTiming::default(),
                    });
                }
                ExecuteStreamFrame::Statement {
                    columns,
                    rows_affected,
                    ..
                } => {
                    if let Some(reply) = reply.as_mut() {
                        reply.statements.push(crate::db_execute::StatementResult {
                            rows: Vec::new(),
                            columns,
                            rows_affected,
                        });
                    }
                }
                ExecuteStreamFrame::Rows(rows) => {
                    if let Some(stmt) = reply.as_mut().and_then(|r| r.statements.last_mut()) {
                        stmt.rows.extend(rows);
                    }
                }
                ExecuteStreamFrame::End(timing) => {
                    if let Some(reply) = reply.as_mut() {
                        reply.timing = timing;
                    }
                }
                ExecuteStreamFrame::Err(err) => return Err(err),
            }
        }
        reply.ok_or_else(|| PluginError::unavailable("streamed reply ended before its final frame"))
    }
}

/// Forwards a streamed reply frame by frame, passing on only what the
/// decoder accepted.
///
/// Feed it the bytes as they arrive; it appends the bytes of every frame it
/// accepted, whole, to the output, and holds back a frame still arriving.
/// The first error ends the relay: the caller ends its output with one `Err`
/// frame ([`encode_execute_stream_error`]), which a reader accepts at any
/// frame boundary. The decoder keeps no rows, so the relay holds at most one
/// frame.
#[derive(Debug)]
pub struct ExecuteStreamRelay {
    /// The sans-IO decoder, in streaming mode.
    decoder: ExecuteStreamDecoder,
    /// Bytes received but not forwarded yet: the frame being assembled.
    held: Vec<u8>,
    /// Stream bytes forwarded so far.
    forwarded: u64,
}

impl ExecuteStreamRelay {
    /// A relay that holds the stream to `limits`.
    #[must_use]
    pub fn new(limits: ExecuteStreamLimits) -> Self {
        Self {
            decoder: ExecuteStreamDecoder::streaming(limits),
            held: Vec::new(),
            forwarded: 0,
        }
    }

    /// Feeds the next bytes and appends the frames they completed to `out`.
    ///
    /// # Errors
    ///
    /// The decoder's errors (see [`ExecuteStreamDecoder::push`]). Frames
    /// completed by the same bytes before the failure are not forwarded.
    pub fn push(&mut self, bytes: &[u8], out: &mut Vec<u8>) -> Result<()> {
        self.held.extend_from_slice(bytes);
        self.decoder.push(bytes)?;
        let accepted = self.decoder.consumed().saturating_sub(self.forwarded);
        let accepted = usize::try_from(accepted)
            .unwrap_or(usize::MAX)
            .min(self.held.len());
        out.extend(self.held.drain(..accepted));
        release_wide_buffer(&mut self.held);
        self.forwarded = self
            .forwarded
            .saturating_add(u64::try_from(accepted).unwrap_or(u64::MAX));
        Ok(())
    }

    /// True once the final frame (`End` or `Err`) has been forwarded.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        self.decoder.is_finished()
    }

    /// Checks the stream ended with its final frame.
    ///
    /// # Errors
    ///
    /// `unavailable` when it did not.
    pub fn finish(&self) -> Result<()> {
        if self.is_finished() {
            Ok(())
        } else {
            Err(PluginError::unavailable(
                "streamed reply ended before its final frame",
            ))
        }
    }
}

/// A reader that relays another stream's frames through an
/// [`ExecuteStreamRelay`].
struct RelayReader {
    /// The untrusted stream.
    inner: Option<Pin<Box<dyn AsyncRead + Send>>>,
    /// The relay state machine.
    relay: ExecuteStreamRelay,
    /// Validated bytes not read yet.
    out: Vec<u8>,
    /// How much of `out` has been read.
    pos: usize,
    /// Read buffer for `inner`.
    chunk: Vec<u8>,
    /// The final frame has arrived and is held in `out` until `inner` ends,
    /// so bytes after it fail the reply whatever the chunk boundaries.
    awaiting_eof: bool,
}

impl RelayReader {
    /// Replaces whatever is left with one `Err` frame and stops reading.
    fn end_with(&mut self, err: &PluginError) {
        self.inner = None;
        self.awaiting_eof = false;
        self.out = encode_execute_stream_error(err).unwrap_or_default();
        self.pos = 0;
    }
}

impl AsyncRead for RelayReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let this = &mut *self;
        loop {
            if this.pos < this.out.len() && !this.awaiting_eof {
                let n = (this.out.len() - this.pos).min(buf.remaining());
                buf.put_slice(&this.out[this.pos..this.pos + n]);
                this.pos += n;
                if this.pos == this.out.len() {
                    this.out.clear();
                    release_wide_buffer(&mut this.out);
                    this.pos = 0;
                }
                return Poll::Ready(Ok(()));
            }
            let Some(inner) = this.inner.as_mut() else {
                return Poll::Ready(Ok(()));
            };
            if this.chunk.is_empty() {
                this.chunk = vec![0u8; READ_CHUNK_BYTES];
            }
            let mut read = ReadBuf::new(&mut this.chunk);
            match inner.as_mut().poll_read(cx, &mut read) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(err)) => {
                    let err = read_failure(&err);
                    this.end_with(&err);
                }
                Poll::Ready(Ok(())) => {
                    let filled = read.filled().len();
                    if filled == 0 {
                        if this.awaiting_eof {
                            this.awaiting_eof = false;
                            this.inner = None;
                        } else if let Err(err) = this.relay.finish() {
                            this.end_with(&err);
                        } else {
                            this.inner = None;
                        }
                        continue;
                    }
                    let mut out = std::mem::take(&mut this.out);
                    let pushed = this.relay.push(&this.chunk[..filled], &mut out);
                    this.out = out;
                    match pushed {
                        Err(err) => this.end_with(&err),
                        Ok(()) if this.relay.is_finished() => this.awaiting_eof = true,
                        Ok(()) => {}
                    }
                }
            }
        }
    }
}

impl ExecuteStream {
    /// This stream relayed through an [`ExecuteStreamRelay`] under `limits`:
    /// the bytes read from the result are only whole frames the decoder
    /// accepted, and a stream that breaks (a malformed frame, a budget
    /// overrun, a failed read, an early end) ends with one `Err` frame.
    ///
    /// Inline frames are checked at once; a reader is checked as it is
    /// read, holding at most one frame.
    #[must_use]
    pub fn validated(self, limits: ExecuteStreamLimits) -> Self {
        match self.into_body() {
            ExecuteStreamBody::Inline(bytes) => {
                let mut relay = ExecuteStreamRelay::new(limits);
                let mut out = Vec::with_capacity(bytes.len());
                let checked = relay.push(&bytes, &mut out).and_then(|()| relay.finish());
                match checked {
                    Ok(()) => Self::inline(out),
                    Err(err) => Self::inline(encode_execute_stream_error(&err).unwrap_or_default()),
                }
            }
            ExecuteStreamBody::Reader(inner) => Self::reader(Box::pin(RelayReader {
                inner: Some(inner),
                relay: ExecuteStreamRelay::new(limits),
                out: Vec::new(),
                pos: 0,
                chunk: Vec::new(),
                awaiting_eof: false,
            })),
        }
    }

    /// Reads this stream frame by frame (see [`ExecuteFrames`]).
    #[must_use]
    pub fn frames(self, limits: ExecuteStreamLimits) -> ExecuteFrames {
        ExecuteFrames::new(self, limits)
    }
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc, clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use crate::db_execute::StatementResult;
    use crate::db_stream::encode_execute_stream;
    use crate::db_value::{DbType, DbValue};
    use crate::PluginErrorCode;

    fn limits() -> ExecuteStreamLimits {
        ExecuteStreamLimits {
            max_bytes: 64 * 1024 * 1024,
            bytes_limit: "maxStreamedResultBytes",
            max_rows: 250_000,
            rows_limit: "maxStreamedResultRows",
        }
    }

    fn columns() -> Vec<DbColumn> {
        vec![
            DbColumn {
                name: "id".into(),
                db_type: DbType::Int64,
            },
            DbColumn {
                name: "body".into(),
                db_type: DbType::Text,
            },
        ]
    }

    fn rows(from: usize, n: usize, width: usize) -> Vec<DbRow> {
        (from..from + n)
            .map(|i| DbRow {
                values: vec![
                    DbValue::Int64(i64::try_from(i).unwrap()),
                    DbValue::Text("x".repeat(width)),
                ],
            })
            .collect()
    }

    fn reply(n: usize, width: usize) -> ExecuteReply {
        ExecuteReply {
            operation_id: "op".into(),
            statements: vec![StatementResult {
                rows: rows(0, n, width),
                columns: columns(),
                rows_affected: 0,
            }],
            timing: DbTiming::default(),
        }
    }

    /// A small reply read ahead from the channel travels inline, so the
    /// receiver needs no pull round trips; it decodes to the reply sent.
    #[tokio::test]
    async fn a_small_streamed_reply_settles_inline() {
        let (writer, stream) = execute_stream_channel();
        let expected = reply(3, 40);
        let sent = expected.clone();
        let producer = tokio::spawn(async move { writer.reply(&sent).await });
        let settled = stream.settle_inline(64 * 1024).await;
        producer.await.unwrap().unwrap();
        let ExecuteStreamBody::Inline(bytes) = settled.into_body() else {
            panic!("a reply under the limit is answered inline");
        };
        assert_eq!(bytes, encode_execute_stream(&expected).unwrap());
    }

    /// A reply past the limit stays behind a reader that replays what was
    /// read ahead: the receiver sees every byte, in order, and the producer
    /// is not made to finish before the reply is handed on.
    #[tokio::test]
    async fn a_large_streamed_reply_stays_a_stream_with_every_byte() {
        let (writer, stream) = execute_stream_channel();
        let expected = reply(2_000, 300);
        let sent = expected.clone();
        let producer = tokio::spawn(async move { writer.reply(&sent).await });
        let settled = stream.settle_inline(16 * 1024).await;
        let ExecuteStreamBody::Reader(reader) = settled.into_body() else {
            panic!("a reply past the limit stays a stream");
        };
        let got = ExecuteStream::reader(reader)
            .frames(limits())
            .collect()
            .await
            .unwrap();
        producer.await.unwrap().unwrap();
        assert_eq!(got, expected);
    }

    /// A read error met while reading ahead reaches the receiver after the
    /// bytes read before it, as the original reader would have raised it.
    #[tokio::test]
    async fn a_read_error_while_settling_is_replayed() {
        struct Broken(bool);
        impl AsyncRead for Broken {
            fn poll_read(
                mut self: Pin<&mut Self>,
                _cx: &mut Context<'_>,
                buf: &mut ReadBuf<'_>,
            ) -> Poll<std::io::Result<()>> {
                if self.0 {
                    return Poll::Ready(Err(std::io::Error::other("wire cut")));
                }
                self.0 = true;
                buf.put_slice(b"abc");
                Poll::Ready(Ok(()))
            }
        }
        let settled = ExecuteStream::reader(Box::pin(Broken(false)))
            .settle_inline(1024)
            .await;
        let ExecuteStreamBody::Reader(mut reader) = settled.into_body() else {
            panic!("a failed read is not answered inline");
        };
        let mut first = [0u8; 8];
        let n = reader.read(&mut first).await.unwrap();
        assert_eq!(&first[..n], b"abc");
        let err = reader
            .read(&mut first)
            .await
            .expect_err("the error follows");
        assert_eq!(err.to_string(), "wire cut");
    }

    /// One read hands over every frame already waiting, not one frame per
    /// read, so a receiver across the RPC pulls a window at a time.
    #[tokio::test]
    async fn one_read_takes_every_waiting_frame() {
        let (writer, stream) = execute_stream_channel();
        writer.head("op", 1).await.unwrap();
        writer.statement(0, &columns(), 0).await.unwrap();
        writer.rows(&rows(0, 2, 10)).await.unwrap();
        let ExecuteStreamBody::Reader(mut reader) = stream.into_body() else {
            panic!("a channel stream is a reader");
        };
        let mut buf = vec![0u8; 64 * 1024];
        let n = reader.read(&mut buf).await.unwrap();
        let mut expected = encoded_execute_stream_frame_bytes(&ExecuteStreamFrame::Head {
            operation_id: "op".into(),
            statement_count: 1,
        })
        .unwrap();
        expected.extend(
            encoded_execute_stream_frame_bytes(&ExecuteStreamFrame::Statement {
                index: 0,
                columns: columns(),
                rows_affected: 0,
            })
            .unwrap(),
        );
        for frame in encode_rows_frames(&rows(0, 2, 10)).unwrap() {
            expected.extend(frame);
        }
        assert_eq!(&buf[..n], expected.as_slice());
        drop(writer);
    }

    /// Frames sent through the channel reach the reader in order, and the
    /// reader reassembles the reply the producer sent.
    #[tokio::test]
    async fn a_channel_carries_a_reply_frame_by_frame() {
        let (writer, stream) = execute_stream_channel();
        let expected = reply(500, 300);
        let sent = expected.clone();
        let producer = tokio::spawn(async move { writer.reply(&sent).await });
        let got = stream.frames(limits()).collect().await.unwrap();
        producer.await.unwrap().unwrap();
        assert_eq!(got, expected);
    }

    /// The writer waits while the reader is behind: it can get at most the
    /// buffered frames ahead before anyone reads.
    #[tokio::test]
    async fn a_slow_reader_holds_the_writer_back() {
        let (writer, stream) = execute_stream_channel();
        writer.head("op", 1).await.unwrap();
        writer.statement(0, &columns(), 0).await.unwrap();
        let mut sent = 2usize;
        loop {
            let one = rows(sent, 1, 10);
            match tokio::time::timeout(std::time::Duration::from_millis(50), writer.rows(&one))
                .await
            {
                Ok(done) => {
                    done.unwrap();
                    sent += 1;
                }
                Err(_) => break,
            }
            assert!(sent < 64, "the writer never waited");
        }
        assert_eq!(
            sent, DB_STREAM_BUFFERED_FRAMES,
            "frames ahead of the reader"
        );
        drop(stream);
    }

    /// Once the reader drops the stream every send fails as `cancelled`,
    /// and `closed` resolves, so a producer stops and releases its work.
    #[tokio::test]
    async fn an_abandoned_reader_cancels_the_writer() {
        let (writer, stream) = execute_stream_channel();
        drop(stream);
        writer.closed().await;
        assert!(writer.is_closed());
        let err = writer.head("op", 1).await.unwrap_err();
        assert_eq!(err.code, PluginErrorCode::Cancelled);
    }

    /// A failing writer's `Err` frame arrives after the frames it sent,
    /// even while the channel is full, and the reader reports it.
    #[tokio::test]
    async fn a_failure_follows_the_frames_already_sent() {
        let (writer, stream) = execute_stream_channel();
        writer.head("op", 1).await.unwrap();
        writer.statement(0, &columns(), 0).await.unwrap();
        writer.rows(&rows(0, 1, 4)).await.unwrap();
        writer.rows(&rows(1, 1, 4)).await.unwrap();
        writer.fail(&PluginError::deadline_exceeded("too slow"));
        let mut frames = stream.frames(limits());
        let mut seen = Vec::new();
        let err = loop {
            match frames.next().await.unwrap() {
                Ok(frame) => seen.push(frame),
                Err(err) => break err,
            }
        };
        assert_eq!(err.code, PluginErrorCode::DeadlineExceeded);
        assert_eq!(seen.len(), 4, "head, statement and both rows frames first");
        assert!(frames.next().await.is_none());
    }

    /// A writer dropped without its final frame reads as `unavailable`.
    #[tokio::test]
    async fn a_dropped_writer_ends_without_a_final_frame() {
        let (writer, stream) = execute_stream_channel();
        writer.head("op", 1).await.unwrap();
        drop(writer);
        let err = stream.frames(limits()).collect().await.unwrap_err();
        assert_eq!(err.code, PluginErrorCode::Unavailable);
    }

    /// A read still waiting at the deadline fails and drops the source.
    #[tokio::test]
    async fn a_passed_deadline_ends_the_read() {
        let (writer, stream) = execute_stream_channel();
        writer.head("op", 1).await.unwrap();
        let deadline = now_unix_ms() + 50;
        let mut frames = stream.frames(limits()).with_deadline(deadline);
        assert!(matches!(
            frames.next().await,
            Some(Ok(ExecuteStreamFrame::Head { .. }))
        ));
        let err = frames.next().await.unwrap().unwrap_err();
        assert_eq!(err.code, PluginErrorCode::DeadlineExceeded);
        writer.closed().await;
    }

    /// Bytes after the final frame fail the reply even when they arrive in
    /// a later read than the `End` frame, read directly or relayed.
    #[tokio::test]
    async fn bytes_after_the_end_frame_in_a_later_read_fail_the_reply() {
        let trailing = || {
            let bytes = encode_execute_stream(&reply(3, 10)).unwrap();
            let extra = encode_execute_stream_error(&PluginError::internal("late")).unwrap();
            ExecuteStream::reader(Box::pin(
                std::io::Cursor::new(bytes).chain(std::io::Cursor::new(extra)),
            ))
        };
        let err = trailing().frames(limits()).collect().await.unwrap_err();
        assert_eq!(err.code, PluginErrorCode::InvalidParams, "{err}");
        let err = trailing()
            .validated(limits())
            .frames(limits())
            .collect()
            .await
            .unwrap_err();
        assert_eq!(err.code, PluginErrorCode::InvalidParams, "{err}");
        let clean = encode_execute_stream(&reply(3, 10)).unwrap();
        let ok = ExecuteStream::reader(Box::pin(std::io::Cursor::new(clean)))
            .validated(limits())
            .frames(limits())
            .collect()
            .await
            .unwrap();
        assert_eq!(ok, reply(3, 10));
    }

    /// Frames already decoded are not handed out past the deadline.
    #[tokio::test]
    async fn queued_frames_stop_at_the_deadline() {
        let stream = ExecuteStream::from_reply(&reply(3, 10)).unwrap();
        let mut frames = stream.frames(limits()).with_deadline(now_unix_ms() + 30);
        assert!(matches!(
            frames.next().await,
            Some(Ok(ExecuteStreamFrame::Head { .. }))
        ));
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;
        let err = frames.next().await.unwrap().unwrap_err();
        assert_eq!(err.code, PluginErrorCode::DeadlineExceeded);
        assert!(frames.next().await.is_none());
    }

    /// A reader with no room for the last frame by the deadline gets
    /// `deadline_exceeded` after the frames it had, not a missing end.
    #[tokio::test]
    async fn an_end_that_misses_the_deadline_ends_with_deadline_exceeded() {
        let (writer, stream) = execute_stream_channel();
        writer.head("op", 1).await.unwrap();
        writer.statement(0, &columns(), 0).await.unwrap();
        for i in 2..DB_STREAM_BUFFERED_FRAMES {
            writer.rows(&rows(i, 1, 4)).await.unwrap();
        }
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(30);
        writer.end_by(&DbTiming::default(), deadline).await;
        let err = stream.frames(limits()).collect().await.unwrap_err();
        assert_eq!(err.code, PluginErrorCode::DeadlineExceeded, "{err}");
    }

    /// The relay forwards exactly the bytes of a valid stream, however the
    /// input is split.
    #[test]
    fn the_relay_forwards_a_valid_stream_unchanged() {
        let bytes = encode_execute_stream(&reply(300, 200)).unwrap();
        for split in [1usize, 7, 4096, bytes.len()] {
            let mut relay = ExecuteStreamRelay::new(limits());
            let mut out = Vec::new();
            for piece in bytes.chunks(split) {
                relay.push(piece, &mut out).unwrap();
            }
            relay.finish().unwrap();
            assert_eq!(out, bytes, "split {split}");
        }
    }

    /// A stream that breaks mid-frame forwards only whole accepted frames,
    /// and the validated reader then ends with an `Err` frame.
    #[tokio::test]
    async fn a_truncated_stream_relays_whole_frames_then_an_error() {
        let bytes = encode_execute_stream(&reply(3000, 200)).unwrap();
        let cut = bytes[..bytes.len() / 2].to_vec();
        let stream = ExecuteStream::reader(Box::pin(std::io::Cursor::new(cut))).validated(limits());
        let mut frames = stream.frames(limits());
        let mut rows_seen = 0usize;
        let err = loop {
            match frames.next().await.unwrap() {
                Ok(ExecuteStreamFrame::Rows(rows)) => rows_seen += rows.len(),
                Ok(_) => {}
                Err(err) => break err,
            }
        };
        assert_eq!(err.code, PluginErrorCode::Unavailable);
        assert!(
            rows_seen > 0 && rows_seen < 3000,
            "{rows_seen} rows before the cut"
        );
    }

    /// Garbage is never forwarded: the validated stream is one `Err` frame.
    #[test]
    fn the_relay_refuses_a_malformed_stream() {
        let stream = ExecuteStream::inline(vec![1, 0, 0, 0, 1, 0, 0, 0, 9, 9, 9, 9, 9, 9, 9, 9])
            .validated(limits());
        let ExecuteStreamBody::Inline(bytes) = stream.into_body() else {
            panic!("inline stays inline");
        };
        let err = crate::db_stream::decode_execute_stream(&bytes, limits()).unwrap_err();
        assert_eq!(err.code, PluginErrorCode::InvalidParams);
    }
}
