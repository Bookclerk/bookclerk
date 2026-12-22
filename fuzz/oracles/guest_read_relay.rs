//! Shared oracle for the `guest_read_relay` fuzz target and the
//! `bookclerk-library` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A plugin's read on its database binding reaches it frame by frame: the
//! host decodes the adapter's frames and checks each against the
//! receipt-wrapped request (`bookclerk_library_schema::GuestReadRelay`) before
//! passing it on. The input's first byte picks the guest request (how many
//! statements and their row cap), the second the chunk size the frame bytes
//! are fed in, and the rest is the adapter's stream. The invariant: the
//! relay accepts exactly what the inline path accepts (decoding the whole
//! stream, then `bookclerk_library_schema::check_guest_read_reply`), and hands out
//! the same guest reply; where both refuse, the codes agree except that the
//! relay may report a conflicting or malformed receipt first.

use bookclerk_library_schema::{check_guest_read_reply, GuestReadRelay, RelayedFrame};
use bookclerk_plugin_abi::{
    decode_execute_stream, DbCapabilities, DbPlanStatementKind, DbResultSelection, DbTiming,
    DbValue, ExecuteReply, ExecuteRequest, ExecuteStreamDecoder, ExecuteStreamFrame,
    ExecuteStreamLimits, PluginError, PluginErrorCode, StatementResult, TypedDbStatement,
};

/// Largest input worth checking.
pub const MAX_INPUT_BYTES: usize = 128 * 1024;

/// The `operationId` of every request the oracle builds.
pub const OPERATION_ID: &str = "op-read";

/// The guest's `requestHash`.
pub const REQUEST_HASH: &str = "hash-a";

/// The guest read `selector` names: one to three statements, capped at
/// none or a few rows.
#[must_use]
pub fn guest_request(selector: u8) -> ExecuteRequest {
    let count = usize::from(selector % 3) + 1;
    let max_rows = u32::from((selector / 3) % 5);
    ExecuteRequest {
        operation_id: OPERATION_ID.into(),
        request_hash: REQUEST_HASH.into(),
        statements: (0..count)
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

/// `guest` with the read-only receipt wrap's prior-receipt select in front,
/// as the host sends it to the adapter.
#[must_use]
pub fn wrapped(guest: &ExecuteRequest) -> ExecuteRequest {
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

/// Streamed caps with a small cell cap and byte budgets a small input can
/// pass, so every check is reachable. The frame decoder allows far more
/// (its own budget and slack), so a result past these budgets is refused by
/// the relay's and the inline path's measurement of it, which must agree to
/// the byte.
#[must_use]
pub fn caps() -> DbCapabilities {
    let mut caps = DbCapabilities::advertised_sqlite()
        .streamed()
        .unwrap_or_else(DbCapabilities::advertised_sqlite);
    caps.max_cell_bytes = 64;
    caps.max_result_rows = 0;
    caps.max_result_bytes = 1024;
    caps.max_atomic_result_bytes = 2048;
    caps
}

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - Request byte, chunk-size byte, then the adapter's frames.
///
/// # Panics
///
/// When the relay and the inline path disagree.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let [selector, chunk, stream @ ..] = data else {
        return;
    };
    let guest = guest_request(*selector);
    let wrapped = wrapped(&guest);
    let caps = caps();
    let limits = ExecuteStreamLimits::from_capabilities(&caps);
    let chunk = usize::from(*chunk) + 1;

    let inline = decode_execute_stream(stream, limits)
        .and_then(|reply| check_guest_read_reply(&wrapped, &guest, reply, &caps));
    let relayed = relay(stream, limits, chunk, &wrapped, &caps);
    match (inline, relayed) {
        (Ok(inline), Ok(relayed)) => {
            assert_eq!(inline, relayed, "the relay hands out the inline reply");
        }
        (Err(inline), Err(relayed)) => {
            // Decoding failures surface at different points (one push
            // against chunks), so only the checks after a clean decode are
            // held to the same code. The relay checks the prior receipt
            // before the guest rows arrive, so it may report the receipt's
            // refusal (a conflict, or `internal` for a malformed one) where
            // the inline path finds a cap overrun first.
            if decode_execute_stream(stream, limits).is_ok() {
                assert!(
                    inline.code == relayed.code
                        || matches!(
                            relayed.code,
                            PluginErrorCode::Conflict | PluginErrorCode::Internal
                        ),
                    "inline: {inline}; relayed: {relayed}"
                );
            }
        }
        (Ok(_), Err(err)) => panic!("the relay refused what the inline path accepts: {err}"),
        (Err(err), Ok(_)) => panic!("the relay passed what the inline path refuses: {err}"),
    }
}

/// Feeds `stream` in `chunk`-byte pieces through a streaming decoder and a
/// [`GuestReadRelay`], and reassembles what the guest receives.
///
/// # Errors
///
/// The decoder's or the relay's refusal.
fn relay(
    stream: &[u8],
    limits: ExecuteStreamLimits,
    chunk: usize,
    wrapped: &ExecuteRequest,
    caps: &DbCapabilities,
) -> Result<ExecuteReply, PluginError> {
    let mut decoder = ExecuteStreamDecoder::streaming(limits);
    let mut relay = GuestReadRelay::new(wrapped.clone(), REQUEST_HASH.into(), caps.clone());
    let mut out = ExecuteReply {
        operation_id: String::new(),
        statements: Vec::new(),
        timing: DbTiming::default(),
    };
    for piece in stream.chunks(chunk) {
        let mut frames: Vec<ExecuteStreamFrame> = Vec::new();
        decoder.push_frames(piece, &mut frames)?;
        for frame in frames {
            for relayed in relay.push(frame)? {
                apply(&mut out, relayed);
            }
        }
    }
    decoder.finish()?;
    assert!(
        relay.is_finished(),
        "a stream the decoder finished cleanly ended the relay too"
    );
    Ok(out)
}

/// Adds one relayed frame to the reply the guest assembles.
fn apply(out: &mut ExecuteReply, frame: RelayedFrame) {
    match frame {
        RelayedFrame::Head { operation_id, .. } => out.operation_id = operation_id,
        RelayedFrame::Statement {
            columns,
            rows_affected,
            ..
        } => out.statements.push(StatementResult {
            columns,
            rows: Vec::new(),
            rows_affected,
        }),
        RelayedFrame::Rows(rows) => match out.statements.last_mut() {
            Some(open) => open.rows.extend(rows),
            None => panic!("the relay handed out rows outside a statement"),
        },
        RelayedFrame::End(timing) => out.timing = timing,
    }
}
