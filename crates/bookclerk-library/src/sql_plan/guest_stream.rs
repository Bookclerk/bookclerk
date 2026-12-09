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
async fn relay_read(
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

#[cfg(test)]
mod tests {
    //! [`GuestReadRelay`] against the inline path: for every reply, relaying
    //! its frames accepts exactly what validating and unwrapping it whole
    //! accepts, and hands out the same guest reply.

    use bookclerk_plugin_abi::{
        encode_execute_stream, DbColumn, DbPlanStatementKind, DbResultSelection, DbRow, DbTiming,
        DbType, DbValue, ExecuteReply, ExecuteRequest, ExecuteStreamDecoder, ExecuteStreamLimits,
        PluginErrorCode, StatementResult, TypedDbStatement,
    };

    use super::*;

    /// A guest read of `n` statements, each capped at `max_rows`.
    fn guest_request(n: usize, max_rows: u32) -> ExecuteRequest {
        ExecuteRequest {
            operation_id: "op-read".into(),
            request_hash: "hash-a".into(),
            statements: (0..n)
                .map(|i| TypedDbStatement {
                    sql: format!("SELECT v FROM t{i}"),
                    parameters: vec![],
                    kind: DbPlanStatementKind::Select,
                    max_rows,
                    result_selection: DbResultSelection::Rows,
                    parameter_sets: Vec::new(),
                })
                .collect(),
            deadline_unix_ms: 0,
        }
    }

    /// `guest` with the read-only receipt wrap's prior select in front.
    fn wrapped(guest: &ExecuteRequest) -> ExecuteRequest {
        let mut wrapped = guest.clone();
        wrapped.statements.insert(
            0,
            TypedDbStatement {
                sql: "SELECT operation_id, request_hash, status, payload, created_at \
                      FROM bookclerk_receipts WHERE operation_id = ?"
                    .into(),
                parameters: vec![DbValue::Text(guest.operation_id.clone())],
                kind: DbPlanStatementKind::Select,
                max_rows: 1,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            },
        );
        wrapped.request_hash.clear();
        wrapped
    }

    /// A text column named `name`.
    fn column(name: &str) -> DbColumn {
        DbColumn {
            name: name.into(),
            db_type: DbType::Text,
        }
    }

    /// The adapter's reply to `wrapped(guest)`: a prior select holding
    /// `prior_hash` when given, then `rows[i]` text rows per statement.
    fn adapter_reply(prior_hash: Option<&str>, rows: &[Vec<String>]) -> ExecuteReply {
        let prior_rows = prior_hash
            .map(|hash| {
                vec![DbRow {
                    values: vec![
                        DbValue::Text("op-read".into()),
                        DbValue::Text(hash.into()),
                        DbValue::Text("ok".into()),
                        DbValue::Text(String::new()),
                        DbValue::Text(String::new()),
                    ],
                }]
            })
            .unwrap_or_default();
        let mut statements = vec![StatementResult {
            columns: [
                "operation_id",
                "request_hash",
                "status",
                "payload",
                "created_at",
            ]
            .into_iter()
            .map(column)
            .collect(),
            rows: prior_rows,
            rows_affected: 0,
        }];
        statements.extend(rows.iter().map(|texts| {
            StatementResult {
                columns: vec![column("v")],
                rows: texts
                    .iter()
                    .map(|text| DbRow {
                        values: vec![DbValue::Text(text.clone())],
                    })
                    .collect(),
                rows_affected: 0,
            }
        }));
        ExecuteReply {
            operation_id: "op-read".into(),
            statements,
            timing: DbTiming::default(),
        }
    }

    /// Caps with a small cell cap and no row cap of their own.
    fn caps() -> DbCapabilities {
        let mut caps = DbCapabilities::advertised_sqlite()
            .streamed()
            .unwrap_or_else(DbCapabilities::advertised_sqlite);
        caps.max_cell_bytes = 64;
        caps.max_result_rows = 0;
        caps
    }

    /// What the inline path makes of `reply`.
    fn inline(
        guest: &ExecuteRequest,
        reply: &ExecuteReply,
        caps: &DbCapabilities,
    ) -> Result<ExecuteReply, PluginError> {
        check_guest_read_reply(&wrapped(guest), guest, reply.clone(), caps)
    }

    /// What relaying `reply`'s frames makes of it, reassembled.
    fn relayed(
        guest: &ExecuteRequest,
        reply: &ExecuteReply,
        caps: &DbCapabilities,
    ) -> Result<ExecuteReply, PluginError> {
        let bytes = encode_execute_stream(reply).expect("encode");
        let limits = ExecuteStreamLimits::from_capabilities(caps);
        let mut decoder = ExecuteStreamDecoder::streaming(limits);
        let mut frames = Vec::new();
        decoder.push_frames(&bytes, &mut frames).expect("decode");
        let mut relay =
            GuestReadRelay::new(wrapped(guest), guest.request_hash.clone(), caps.clone());
        let mut out = ExecuteReply {
            operation_id: String::new(),
            statements: Vec::new(),
            timing: DbTiming::default(),
        };
        for frame in frames {
            for relayed in relay.push(frame)? {
                match relayed {
                    RelayedFrame::Head { operation_id, .. } => out.operation_id = operation_id,
                    RelayedFrame::Statement {
                        index,
                        columns,
                        rows_affected,
                    } => {
                        assert_eq!(usize::try_from(index).ok(), Some(out.statements.len()));
                        out.statements.push(StatementResult {
                            columns,
                            rows: Vec::new(),
                            rows_affected,
                        });
                    }
                    RelayedFrame::Rows(rows) => out
                        .statements
                        .last_mut()
                        .expect("rows inside a statement")
                        .rows
                        .extend(rows),
                    RelayedFrame::End(timing) => out.timing = timing,
                }
            }
        }
        assert!(relay.is_finished(), "the relay saw the end");
        Ok(out)
    }

    /// Both paths agree on `reply`: the same guest reply, or errors of the
    /// same code.
    fn assert_agree(guest: &ExecuteRequest, reply: &ExecuteReply) -> Option<PluginErrorCode> {
        let caps = caps();
        match (inline(guest, reply, &caps), relayed(guest, reply, &caps)) {
            (Ok(a), Ok(b)) => {
                assert_eq!(a, b, "the relay hands out the inline reply");
                None
            }
            (Err(a), Err(b)) => {
                // The relay checks the prior receipt before the guest rows
                // arrive, so a conflicting (or malformed: `internal`)
                // receipt is reported first; the inline path finds a cap
                // overrun first. Both refuse.
                assert!(
                    a.code == b.code
                        || matches!(
                            b.code,
                            PluginErrorCode::Conflict | PluginErrorCode::Internal
                        ),
                    "inline: {a}; relayed: {b}"
                );
                Some(b.code)
            }
            (a, b) => panic!("inline {a:?} and relayed {b:?} disagree"),
        }
    }

    fn texts(n: usize, len: usize) -> Vec<String> {
        (0..n).map(|i| format!("{i:0len$}")).collect()
    }

    #[test]
    fn a_read_relays_the_guest_statements_without_the_wrapper() {
        let guest = guest_request(2, 0);
        let reply = adapter_reply(None, &[texts(3, 4), texts(5, 4)]);
        assert_eq!(assert_agree(&guest, &reply), None);
        let out = relayed(&guest, &reply, &caps()).expect("relayed");
        assert_eq!(out.statements.len(), 2);
        assert_eq!(out.statements[1].rows.len(), 5);
    }

    #[test]
    fn a_prior_receipt_for_the_same_request_is_ignored() {
        let guest = guest_request(1, 0);
        let reply = adapter_reply(Some("hash-a"), &[texts(2, 4)]);
        assert_eq!(assert_agree(&guest, &reply), None);
    }

    #[test]
    fn two_prior_receipt_rows_are_refused() {
        let guest = guest_request(1, 0);
        let mut reply = adapter_reply(Some("hash-a"), &[texts(1, 4)]);
        let again = reply.statements[0].rows[0].clone();
        reply.statements[0].rows.push(again);
        assert!(assert_agree(&guest, &reply).is_some(), "both paths refuse");
    }

    #[test]
    fn a_prior_receipt_under_another_hash_is_a_conflict() {
        let guest = guest_request(1, 0);
        let reply = adapter_reply(Some("hash-b"), &[texts(2, 4)]);
        assert_eq!(
            assert_agree(&guest, &reply),
            Some(PluginErrorCode::Conflict)
        );
    }

    #[test]
    fn rows_past_the_statement_cap_are_refused() {
        let guest = guest_request(1, 3);
        let reply = adapter_reply(None, &[texts(4, 4)]);
        assert_eq!(
            assert_agree(&guest, &reply),
            Some(PluginErrorCode::LimitExceeded)
        );
    }

    #[test]
    fn rows_past_the_streamed_byte_budget_are_refused() {
        // Five 64-byte cells pass a 256-byte budget on their payload alone,
        // inside the frame decoder's framing slack.
        let guest = guest_request(1, 0);
        let reply = adapter_reply(None, &[texts(5, 64)]);
        let mut tight = caps();
        tight.max_result_bytes = 256;
        tight.max_atomic_result_bytes = 256;
        let refused = relayed(&guest, &reply, &tight).expect_err("refused");
        assert_eq!(refused.code, PluginErrorCode::LimitExceeded, "{refused:?}");
        assert!(
            refused.message.contains("maxStreamedResultBytes"),
            "{refused:?}"
        );
        let inline = inline(&guest, &reply, &tight).expect_err("refused inline too");
        assert_eq!(inline.code, PluginErrorCode::LimitExceeded);
        // A result within the budget still relays.
        let small = adapter_reply(None, &[texts(1, 8)]);
        relayed(&guest, &small, &tight).expect("a small result relays");
    }

    #[test]
    fn a_cell_past_the_cell_cap_is_refused() {
        let guest = guest_request(1, 0);
        let reply = adapter_reply(None, &[texts(1, 65)]);
        assert_eq!(
            assert_agree(&guest, &reply),
            Some(PluginErrorCode::LimitExceeded)
        );
    }

    #[test]
    fn a_wrong_echo_or_statement_count_is_unavailable() {
        let guest = guest_request(2, 0);
        let mut reply = adapter_reply(None, &[texts(1, 4), texts(1, 4)]);
        reply.operation_id = "op-other".into();
        assert_eq!(
            assert_agree(&guest, &reply),
            Some(PluginErrorCode::Unavailable)
        );
        let short = adapter_reply(None, &[texts(1, 4)]);
        assert_eq!(
            assert_agree(&guest, &short),
            Some(PluginErrorCode::Unavailable)
        );
    }

    #[test]
    fn frames_out_of_order_or_after_the_end_are_refused() {
        let guest = guest_request(1, 0);
        let mut relay = GuestReadRelay::new(wrapped(&guest), "hash-a".into(), caps());
        let err = relay
            .push(ExecuteStreamFrame::Rows(Vec::new()))
            .expect_err("rows before the head");
        assert_eq!(err.code, PluginErrorCode::Unavailable);

        let mut relay = GuestReadRelay::new(wrapped(&guest), "hash-a".into(), caps());
        relay
            .push(ExecuteStreamFrame::Head {
                operation_id: "op-read".into(),
                statement_count: 2,
            })
            .expect("head");
        let err = relay
            .push(ExecuteStreamFrame::End(DbTiming::default()))
            .expect_err("end before the prior select");
        assert_eq!(err.code, PluginErrorCode::Unavailable);
        let err = relay
            .push(ExecuteStreamFrame::End(DbTiming::default()))
            .expect_err("nothing after a failure");
        assert_eq!(err.code, PluginErrorCode::Unavailable);
    }

    #[test]
    fn an_adapter_error_frame_passes_through() {
        let guest = guest_request(1, 0);
        let mut relay = GuestReadRelay::new(wrapped(&guest), "hash-a".into(), caps());
        let err = relay
            .push(ExecuteStreamFrame::Err(PluginError::deadline_exceeded(
                "slow",
            )))
            .expect_err("the adapter's error");
        assert_eq!(err.code, PluginErrorCode::DeadlineExceeded);
    }

    /// Seeded variations of statement counts, row counts, cell sizes, caps
    /// and receipts: both paths agree on every one.
    #[tokio::test]
    async fn a_reader_that_stops_reading_is_held_to_the_deadline() {
        let guest = guest_request(1, 0);
        let caps = caps();
        let limits = ExecuteStreamLimits::from_capabilities(&caps);
        let (adapter, upstream) = bookclerk_plugin_abi::execute_stream_channel();
        let relay = GuestReadRelay::new(wrapped(&guest), guest.request_hash.clone(), caps.clone());
        // The guest holds its reader and never reads it.
        let (writer, _held) = bookclerk_plugin_abi::execute_stream_channel();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(200);
        let task = bookclerk_config::task::spawn(relay_read(
            upstream.frames(limits),
            relay,
            writer,
            deadline,
        ));
        let prior: Vec<DbColumn> = [
            "operation_id",
            "request_hash",
            "status",
            "payload",
            "created_at",
        ]
        .into_iter()
        .map(column)
        .collect();
        let row = [DbRow {
            values: vec![DbValue::Text("x".into())],
        }];
        let pumped = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            adapter.head("op-read", 2).await?;
            adapter.statement(0, &prior, 0).await?;
            adapter.statement(1, &[column("v")], 0).await?;
            loop {
                adapter.rows(&row).await?;
            }
            #[allow(unreachable_code)]
            Ok::<(), PluginError>(())
        })
        .await;
        assert!(
            matches!(pumped, Ok(Err(_))),
            "past the deadline the relay drops the adapter's stream, so its sends fail"
        );
        tokio::time::timeout(std::time::Duration::from_secs(10), task)
            .await
            .expect("the relay task ends at its deadline")
            .expect("the relay task does not panic");
    }

    #[test]
    fn the_relay_agrees_with_the_inline_path_on_generated_replies() {
        let mut seed: u64 = 0x5eed_1711;
        let mut next = |bound: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            usize::try_from(seed % bound).unwrap_or(0)
        };
        for _ in 0..400 {
            let n = 1 + next(3);
            let cap = u32::try_from(next(6)).unwrap_or(0);
            let guest = guest_request(n, cap);
            let prior = match next(3) {
                0 => None,
                1 => Some("hash-a"),
                _ => Some("hash-z"),
            };
            let replied = match next(5) {
                0 => n.saturating_sub(1),
                1 => n + 1,
                _ => n,
            };
            let rows: Vec<Vec<String>> =
                (0..replied).map(|_| texts(next(7), 1 + next(70))).collect();
            let mut reply = adapter_reply(prior, &rows);
            if next(9) == 0 {
                reply.operation_id = "op-elsewhere".into();
            }
            let _ = assert_agree(&guest, &reply);
        }
    }
}
