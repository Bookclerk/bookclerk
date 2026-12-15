//! Guest reads relayed as they stream.
//!
//! [`execute_guest_streamed_with`] answers a plugin's
//! `GuestDatabase.executeStreamed`. A read-only batch is relayed frame by
//! frame while the adapter produces it: [`GuestReadRelay`] checks each frame
//! against the receipt-wrapped request (the echo, the statement count, each
//! statement's selection, row and cell caps, and the prior-receipt select)
//! and strips the wrapper, so the guest never sees a frame the inline path
//! would have refused. A batch that writes is read whole and unwrapped as
//! [`super::execute_guest_atomic_with`] does, because its rows are only
//! committed once the batch is.

use bookclerk_plugin_abi::{
    DbCapabilities, DbColumn, DbResultSelection, DbRow, DbTiming, ExecuteFrames, ExecuteRequest,
    ExecuteStream, ExecuteStreamFrame, ExecuteStreamWriter, GuestSqlPolicy, LimitExceeded,
    PluginError,
};

use super::guest_receipt::{
    check_read_only_prior, guest_request_is_read_only, unwrap_guest_typed_reply,
    wrap_guest_typed_request, WRAP_PREFIX,
};
use super::reply::{db_value_cell_len, effective_row_cap};

/// One frame for the guest, after [`GuestReadRelay::push`] checked it.
#[derive(Debug, Clone, PartialEq)]
pub enum RelayedFrame {
    /// The head, with the guest's own statement count.
    Head {
        /// Echo of the guest's `operationId`.
        operation_id: String,
        /// Guest statements that follow.
        statement_count: u32,
    },
    /// A guest statement opens.
    Statement {
        /// Guest statement index (the wrapper's index less its prefix).
        index: u32,
        /// Result columns.
        columns: Vec<DbColumn>,
        /// Rows changed (always `0` for a read).
        rows_affected: u64,
    },
    /// Rows of the open guest statement.
    Rows(Vec<DbRow>),
    /// The read ended.
    End(DbTiming),
}

/// Checks a read-only wrapped batch's frames and turns them into the
/// guest's frames (sans-IO: fed one decoded frame at a time).
#[derive(Debug)]
pub struct GuestReadRelay {
    /// The receipt-wrapped request sent to the adapter.
    wrapped: ExecuteRequest,
    /// The guest's `requestHash`, which a prior receipt must match.
    guest_hash: String,
    /// Caps the reply is held to (the streamed caps).
    caps: DbCapabilities,
    /// Where the relay stands.
    state: RelayState,
    /// Encoded bytes the open statement's rows take at least
    /// ([`row_encoded_lower_bound`]).
    statement_bytes: u64,
    /// Encoded bytes every row so far takes at least, all statements.
    reply_bytes: u64,
}

/// Progress of a [`GuestReadRelay`].
#[derive(Debug)]
enum RelayState {
    /// Waiting for the head.
    Head,
    /// Inside the prior-receipt select (wrapped statement `0`), whose rows
    /// are kept until the next statement or the end.
    Prior {
        /// Rows seen so far.
        rows: Vec<DbRow>,
        /// Columns of the select, once opened.
        columns: Option<Vec<DbColumn>>,
    },
    /// Inside guest statement `index` (wrapped index), `rows` rows so far.
    Guest {
        /// Wrapped statement index.
        index: usize,
        /// Rows relayed for it.
        rows: u64,
    },
    /// The read ended; nothing more may come.
    Done,
}

impl GuestReadRelay {
    /// Starts checking the frames of `wrapped`, sent for a guest request
    /// whose hash is `guest_hash`, against `caps`.
    #[must_use]
    pub fn new(wrapped: ExecuteRequest, guest_hash: String, caps: DbCapabilities) -> Self {
        Self {
            wrapped,
            guest_hash,
            caps,
            state: RelayState::Head,
            statement_bytes: 0,
            reply_bytes: 0,
        }
    }

    /// True once the end frame went through.
    #[must_use]
    pub fn is_finished(&self) -> bool {
        matches!(self.state, RelayState::Done)
    }

    /// Checks one frame and returns what the guest receives for it
    /// (nothing for a frame of the prior-receipt select).
    ///
    /// # Errors
    ///
    /// The adapter's own error for an `Err` frame; `unavailable` for a
    /// frame out of order, a missing echo, a wrong statement count or a
    /// shape the request's selection forbids; `limit_exceeded` for a row or
    /// cell cap; `conflict` for a prior receipt under another hash.
    pub fn push(&mut self, frame: ExecuteStreamFrame) -> Result<Vec<RelayedFrame>, PluginError> {
        let state = std::mem::replace(&mut self.state, RelayState::Done);
        match (state, frame) {
            (_, ExecuteStreamFrame::Err(err)) => Err(err),
            (
                RelayState::Head,
                ExecuteStreamFrame::Head {
                    operation_id,
                    statement_count,
                },
            ) => {
                if operation_id != self.wrapped.operation_id {
                    return Err(unavailable(format!(
                        "streamed reply operationId {operation_id:?} does not echo {}",
                        self.wrapped.operation_id
                    )));
                }
                let expected = self.wrapped.statements.len();
                if usize::try_from(statement_count).ok() != Some(expected) || expected < WRAP_PREFIX
                {
                    return Err(unavailable(format!(
                        "streamed reply has {statement_count} statements; request has {expected}"
                    )));
                }
                self.state = RelayState::Prior {
                    rows: Vec::new(),
                    columns: None,
                };
                let guest = expected.saturating_sub(WRAP_PREFIX);
                Ok(vec![RelayedFrame::Head {
                    operation_id,
                    statement_count: u32::try_from(guest).unwrap_or(u32::MAX),
                }])
            }
            (
                RelayState::Prior {
                    rows,
                    columns: None,
                },
                ExecuteStreamFrame::Statement {
                    index: 0, columns, ..
                },
            ) => {
                self.statement_bytes = 0;
                self.state = RelayState::Prior {
                    rows,
                    columns: Some(columns),
                };
                Ok(Vec::new())
            }
            (
                RelayState::Prior {
                    mut rows,
                    columns: Some(columns),
                },
                ExecuteStreamFrame::Rows(more),
            ) => {
                self.check_rows(0, rows.len(), &more)?;
                rows.extend(more);
                self.state = RelayState::Prior {
                    rows,
                    columns: Some(columns),
                };
                Ok(Vec::new())
            }
            (
                RelayState::Prior {
                    rows,
                    columns: Some(columns),
                },
                next,
            ) => {
                self.check_prior(columns, rows)?;
                self.open_guest(WRAP_PREFIX, next)
            }
            (RelayState::Guest { index, rows }, ExecuteStreamFrame::Rows(more)) => {
                self.check_rows(index, usize::try_from(rows).unwrap_or(usize::MAX), &more)?;
                let added = u64::try_from(more.len()).unwrap_or(u64::MAX);
                self.state = RelayState::Guest {
                    index,
                    rows: rows.saturating_add(added),
                };
                Ok(vec![RelayedFrame::Rows(more)])
            }
            (RelayState::Guest { index, .. }, next) => self.open_guest(index + 1, next),
            (_, frame) => Err(unavailable(format!(
                "streamed reply frame {} out of order",
                frame_name(&frame)
            ))),
        }
    }

    /// Checks the end of the current statement's frames: `next` opens
    /// wrapped statement `index`, or ends the reply once every statement
    /// came.
    ///
    /// # Errors
    ///
    /// As [`GuestReadRelay::push`].
    fn open_guest(
        &mut self,
        index: usize,
        next: ExecuteStreamFrame,
    ) -> Result<Vec<RelayedFrame>, PluginError> {
        let total = self.wrapped.statements.len();
        match next {
            ExecuteStreamFrame::Statement {
                index: got,
                columns,
                rows_affected,
            } if usize::try_from(got).ok() == Some(index) && index < total => {
                self.check_columns(index, &columns)?;
                self.statement_bytes = 0;
                self.state = RelayState::Guest { index, rows: 0 };
                Ok(vec![RelayedFrame::Statement {
                    index: u32::try_from(index - WRAP_PREFIX).unwrap_or(u32::MAX),
                    columns,
                    rows_affected,
                }])
            }
            ExecuteStreamFrame::End(timing) if index == total => {
                self.state = RelayState::Done;
                Ok(vec![RelayedFrame::End(timing)])
            }
            ExecuteStreamFrame::End(_) => Err(unavailable(format!(
                "streamed reply ended after {index} of {total} statements"
            ))),
            ExecuteStreamFrame::Err(err) => Err(err),
            other => Err(unavailable(format!(
                "streamed reply frame {} out of order before statement {index}",
                frame_name(&other)
            ))),
        }
    }

    /// Checks the prior-receipt select once its rows are all in.
    ///
    /// # Errors
    ///
    /// As [`check_read_only_prior`].
    fn check_prior(&self, columns: Vec<DbColumn>, rows: Vec<DbRow>) -> Result<(), PluginError> {
        let prior = bookclerk_plugin_abi::StatementResult {
            columns,
            rows,
            rows_affected: 0,
        };
        check_read_only_prior(&prior, &self.guest_hash)
    }

    /// Refuses columns for a statement whose selection returns none.
    ///
    /// # Errors
    ///
    /// `unavailable` for columns on an `affectedRows` or `discard` statement.
    fn check_columns(&self, index: usize, columns: &[DbColumn]) -> Result<(), PluginError> {
        if columns.is_empty() || returns_rows(&self.wrapped, index) {
            return Ok(());
        }
        Err(unavailable(format!(
            "streamed reply statement {index} returned columns for a selection without rows"
        )))
    }

    /// Checks `more` rows of wrapped statement `index`, which already has
    /// `seen` rows, against its selection and the row and cell caps.
    ///
    /// # Errors
    ///
    /// `unavailable` for rows on a statement that returns none;
    /// `limit_exceeded` for `maxResultRows` or `maxCellBytes`.
    fn check_rows(&mut self, index: usize, seen: usize, more: &[DbRow]) -> Result<(), PluginError> {
        if !returns_rows(&self.wrapped, index) {
            return Err(unavailable(format!(
                "streamed reply statement {index} returned rows for a selection without rows"
            )));
        }
        let stmt_max = self
            .wrapped
            .statements
            .get(index)
            .map_or(0, |stmt| stmt.max_rows);
        if let Some(cap) = effective_row_cap(stmt_max, self.caps.max_result_rows) {
            let total = seen.saturating_add(more.len());
            if total > usize::try_from(cap).unwrap_or(usize::MAX) {
                return Err(PluginError::limit_exceeded(LimitExceeded::new(
                    "maxResultRows",
                    u64::from(cap),
                    u64::try_from(total).unwrap_or(u64::MAX),
                )));
            }
        }
        if self.caps.max_cell_bytes > 0 {
            let cap = usize::try_from(self.caps.max_cell_bytes).unwrap_or(usize::MAX);
            for cell in more.iter().flat_map(|row| &row.values) {
                let len = db_value_cell_len(cell);
                if len > cap {
                    return Err(PluginError::limit_exceeded(LimitExceeded::new(
                        "maxCellBytes",
                        u64::from(self.caps.max_cell_bytes),
                        u64::try_from(len).unwrap_or(u64::MAX),
                    )));
                }
            }
        }
        // The inline path measures the encoded statement and reply exactly,
        // which takes the whole result; a relay holds rows only until it
        // forwards them, so it counts a lower bound of their encoded size
        // instead. It never refuses a reply the inline path accepts, and it
        // refuses a result that passes the budget by more than its framing
        // (the frame decoder alone allows framing slack past the budget).
        let added = more
            .iter()
            .map(row_encoded_lower_bound)
            .fold(0u64, u64::saturating_add);
        self.statement_bytes = self.statement_bytes.saturating_add(added);
        self.reply_bytes = self.reply_bytes.saturating_add(added);
        for (cap, used) in [
            (u64::from(self.caps.max_result_bytes), self.statement_bytes),
            (
                u64::from(self.caps.max_atomic_result_bytes),
                self.reply_bytes,
            ),
        ] {
            if cap > 0 && used > cap {
                return Err(PluginError::limit_exceeded(LimitExceeded::new(
                    "maxStreamedResultBytes",
                    cap,
                    used,
                )));
            }
        }
        Ok(())
    }
}

/// Encoded bytes a result row takes at least: each text or blob cell's
/// payload plus the row's and each cell's framing words (a pointer and a
/// list tag per row, two data words per cell). The encoded result is never
/// smaller.
fn row_encoded_lower_bound(row: &DbRow) -> u64 {
    /// Row framing: its pointer in the `rows` list and its `values` tag.
    const ROW_FRAMING: u64 = 16;
    /// Cell framing: a `DbValue`'s two data words.
    const CELL_FRAMING: u64 = 16;
    row.values.iter().fold(ROW_FRAMING, |sum, cell| {
        let payload = u64::try_from(db_value_cell_len(cell)).unwrap_or(u64::MAX);
        sum.saturating_add(CELL_FRAMING).saturating_add(payload)
    })
}

/// True when wrapped statement `index` of `req` selects rows.
fn returns_rows(req: &ExecuteRequest, index: usize) -> bool {
    req.statements
        .get(index)
        .is_some_and(|stmt| match stmt.result_selection {
            DbResultSelection::Rows => true,
            DbResultSelection::AffectedRows | DbResultSelection::Discard => false,
        })
}

/// The frame's kind, for an error message.
fn frame_name(frame: &ExecuteStreamFrame) -> &'static str {
    match frame {
        ExecuteStreamFrame::Head { .. } => "head",
        ExecuteStreamFrame::Statement { .. } => "statement",
        ExecuteStreamFrame::Rows(_) => "rows",
        ExecuteStreamFrame::End(_) => "end",
        ExecuteStreamFrame::Err(_) => "err",
    }
}

/// A malformed reply the guest may retry.
fn unavailable(message: String) -> PluginError {
    PluginError::unavailable(message)
}

/// What the inline path makes of a whole `reply` to `wrapped`, the
/// receipt-wrapped form of the read `guest`: validated against the wrapped
/// request and `caps`, then unwrapped to the guest's statements. A
/// [`GuestReadRelay`] fed the same reply's frames agrees with it.
///
/// # Errors
///
/// As [`super::execute_guest_atomic_with`] after its executor returns.
pub fn check_guest_read_reply(
    wrapped: &ExecuteRequest,
    guest: &ExecuteRequest,
    reply: bookclerk_plugin_abi::ExecuteReply,
    caps: &DbCapabilities,
) -> Result<bookclerk_plugin_abi::ExecuteReply, PluginError> {
    crate::validate_execute_reply(wrapped, &reply, caps)
        .map_err(super::guest_reply_validation_error)?;
    unwrap_guest_typed_reply(reply, guest, caps)
}

/// Answers a guest's `executeStreamed`: authorizes and wraps `req` as
/// [`super::execute_guest_atomic_with`] does, opens the adapter's stream
/// with `open`, and relays a read as it arrives.
///
/// `caps` are the streamed caps ([`DbCapabilities::streamed`]). A
/// read-only batch is answered at once with a stream fed by a task that
/// checks each frame ([`GuestReadRelay`]); the guest reading it slowly
/// slows the adapter, and dropping it drops the adapter's stream. A batch
/// that writes is read whole, validated and unwrapped first.
///
/// # Errors
///
/// As [`super::execute_guest_atomic_with`] before the stream opens; a read's
/// later failures arrive as the stream's `Err` frame.
pub async fn execute_guest_streamed_with<F, Fut>(
    mut req: ExecuteRequest,
    caps: &DbCapabilities,
    policy: &GuestSqlPolicy,
    open: F,
) -> Result<ExecuteStream, PluginError>
where
    F: FnOnce(bookclerk_db_exec::AdapterExecuteRequest) -> Fut,
    Fut: std::future::Future<Output = Result<ExecuteFrames, PluginError>>,
{
    super::authorize_guest_typed_request(&mut req, caps, policy)
        .map_err(super::guest_admission_error)?;
    let guest_req = req.clone();
    let envelope = wrap_guest_typed_request(req, policy.sql_types())?;
    caps.admit_proven_execute(&envelope.request, &envelope.proofs)?;
    let wrapped = envelope.request.clone();
    let frames = open(envelope).await?;
    if !guest_request_is_read_only(&guest_req) {
        let reply = frames.collect().await?;
        crate::validate_execute_reply(&wrapped, &reply, caps)
            .map_err(super::guest_reply_validation_error)?;
        let reply = unwrap_guest_typed_reply(reply, &guest_req, caps)?;
        return ExecuteStream::from_reply(&reply);
    }
    let deadline = relay_deadline(guest_req.deadline_unix_ms);
    let relay = GuestReadRelay::new(wrapped, guest_req.request_hash, caps.clone());
    let (writer, stream) = bookclerk_plugin_abi::execute_stream_channel();
    drop(bookclerk_config::task::spawn(relay_read(
        frames, relay, writer, deadline,
    )));
    Ok(stream)
}

/// When a relay must stop: the guest request's deadline, or
/// [`bookclerk_plugin_abi::DB_STREAM_MAX_LIFE`] from now when it set none.
///
/// # Arguments
///
/// * `deadline_unix_ms` - The guest request's deadline (`0` = none).
///
/// # Returns
///
/// The instant the relay gives up and drops the adapter's stream.
fn relay_deadline(deadline_unix_ms: u64) -> tokio::time::Instant {
    let deadline = bookclerk_plugin_abi::stream_deadline_unix_ms(deadline_unix_ms);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0);
    tokio::time::Instant::now() + std::time::Duration::from_millis(deadline.saturating_sub(now))
}

/// How a relay's frames ended, before the writer is finished.
enum RelayOutcome {
    /// The adapter's `end` frame was accepted: send it with this timing.
    End(DbTiming),
    /// The adapter's frames failed or were refused.
    Failed(PluginError),
    /// The guest dropped its reader.
    ReaderGone,
}

/// Feeds the adapter's `frames` through `relay` into `writer` until the
/// end, a failure, the guest dropping its reader, or `deadline`. Each of
/// those drops `frames` and so the adapter's stream; a guest that holds its
/// reader without reading is held to `deadline` too, since the relay's
/// sends to it count against the same bound as its reads.
pub async fn relay_read(
    frames: ExecuteFrames,
    relay: GuestReadRelay,
    writer: ExecuteStreamWriter,
    deadline: tokio::time::Instant,
) {
    let outcome = tokio::time::timeout_at(deadline, relay_frames(frames, relay, &writer)).await;
    match outcome {
        Ok(RelayOutcome::End(timing)) => {
            // A reader that went away, or one that stopped reading until the
            // deadline (which then gets `deadline_exceeded`), is the only
            // failure left.
            writer.end_by(&timing, deadline).await;
        }
        Ok(RelayOutcome::Failed(err)) => writer.fail(&err),
        Ok(RelayOutcome::ReaderGone) => {}
        Err(_) => writer.fail(&PluginError::deadline_exceeded(
            "the streamed read was not finished before its deadline",
        )),
    }
}

/// The relay loop of [`relay_read`]: every frame up to `end`, sent to
/// `writer` as the relay accepts it.
///
/// # Returns
///
/// How the frames ended.
async fn relay_frames(
    mut frames: ExecuteFrames,
    mut relay: GuestReadRelay,
    writer: &ExecuteStreamWriter,
) -> RelayOutcome {
    loop {
        let next = tokio::select! {
            biased;
            () = writer.closed() => return RelayOutcome::ReaderGone,
            next = frames.next() => next,
        };
        let frame = match next {
            Some(Ok(frame)) => frame,
            Some(Err(err)) => return RelayOutcome::Failed(err),
            None => {
                return RelayOutcome::Failed(PluginError::unavailable(
                    "the streamed reply ended without an end frame",
                ))
            }
        };
        let out = match relay.push(frame) {
            Ok(out) => out,
            Err(err) => return RelayOutcome::Failed(err),
        };
        for frame in out {
            let sent = match frame {
                RelayedFrame::Head {
                    operation_id,
                    statement_count,
                } => writer.head(&operation_id, statement_count).await,
                RelayedFrame::Statement {
                    index,
                    columns,
                    rows_affected,
                } => writer.statement(index, &columns, rows_affected).await,
                RelayedFrame::Rows(rows) => writer.rows(&rows).await.map(drop),
                RelayedFrame::End(timing) => return RelayOutcome::End(timing),
            };
            if sent.is_err() {
                return RelayOutcome::ReaderGone;
            }
        }
    }
}
