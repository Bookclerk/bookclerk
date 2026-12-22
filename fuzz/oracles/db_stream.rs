//! Shared oracle for the `db_stream` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! A database adapter answers `executeStreamed` with consecutive
//! single-segment Cap'n Proto frames that the host reassembles under its
//! streamed result budget. The input's first byte picks the budget, the
//! second the chunk size the bytes are fed in, and the rest is the stream.
//! The invariants:
//!
//! - decoding the stream in one push and in chunks agree: both succeed with
//!   the same reply, or both fail;
//! - an accepted reply stays within the budget: no statement has more rows
//!   than the row cap;
//! - an accepted reply re-encodes to frames that decode to the same reply;
//! - a streaming decoder (the one a row-at-a-time `iterate()` reads with)
//!   fed the same chunks accepts exactly what one push accepts, hands out
//!   every row of it once and in order, and finishes with the same reply
//!   minus its rows;
//! - a relay (`ExecuteStreamRelay`, what the host and the launcher forward
//!   an adapter's stream through) fed the same chunks forwards only a
//!   prefix of the input, and what it forwards, ended with its `Err` frame
//!   when it failed, decodes to the same reply one push accepts, or fails
//!   where one push fails;
//! - the frame meter (`ExecuteFrameMeter`, what the host charges a wide
//!   frame's memory by) fed the same chunks reports the widest frame's
//!   length exactly, as a walk over the frame headers finds it, and before
//!   the frame's last chunk is in, and names the frame still arriving.

use bookclerk_plugin_abi::{
    decode_execute_stream, encode_execute_stream, encode_execute_stream_error, DbCapabilities,
    DbRow, ExecuteFrameMeter, ExecuteReply, ExecuteStreamDecoder, ExecuteStreamFrame,
    ExecuteStreamLimits, ExecuteStreamRelay, PluginError, PluginErrorCode,
    FINAL_ERR_ALLOWANCE_BYTES, FIRST_PARTY_MAX_STREAMED_RESULT_BYTES,
};

/// Largest input worth checking; a frame the wire would carry is far
/// smaller than this.
pub const MAX_INPUT_BYTES: usize = 128 * 1024;

/// The budgets the first input byte selects.
pub const BUDGETS: u8 = 3;

/// The budget `selector` names.
///
/// # Arguments
///
/// * `selector` - Input byte; reduced modulo [`BUDGETS`].
#[must_use]
pub fn limits_for(selector: u8) -> ExecuteStreamLimits {
    match selector % BUDGETS {
        // A tiny budget, so the row and byte ceilings are reachable.
        0 => ExecuteStreamLimits {
            max_bytes: 4096,
            bytes_limit: "maxStreamedResultBytes",
            max_rows: 4,
            rows_limit: "maxStreamedResultRows",
        },
        // First-party sqlite as the host reads it.
        1 => ExecuteStreamLimits::from_capabilities(&DbCapabilities::advertised_sqlite()),
        // An adapter that does not stream: inline caps apply.
        _ => {
            let mut caps = DbCapabilities::advertised_sqlite();
            caps.max_streamed_result_bytes = 0;
            caps.max_streamed_result_rows = 0;
            let limits = ExecuteStreamLimits::from_capabilities(&caps);
            debug_assert!(limits.max_bytes < FIRST_PARTY_MAX_STREAMED_RESULT_BYTES);
            limits
        }
    }
}

/// Checks that a receiver under `selector`'s budget refuses a stream once
/// its raw bytes pass the budget's ceiling, whatever the bytes are.
///
/// Fuzz inputs are capped at [`MAX_INPUT_BYTES`], below every budget's raw
/// ceiling (the budget plus a window of slack), so [`check`] cannot reach
/// this rejection on its own; the corpus replay test calls this once per
/// budget instead.
///
/// # Arguments
///
/// * `selector` - Budget byte, as the first input byte of [`check`].
///
/// # Panics
///
/// When bytes past the ceiling are accepted, or the refusal is not the
/// budget's typed byte limit.
pub fn check_raw_ceiling(selector: u8) {
    let limits = limits_for(selector);
    // A frame may end past the raw ceiling only if it is a final `Err`
    // (a relay's trailer), so bytes are buffered up to that allowance more.
    let ceiling =
        usize::try_from(limits.raw_ceiling() + FINAL_ERR_ALLOWANCE_BYTES).unwrap_or(usize::MAX);
    let mut decoder = ExecuteStreamDecoder::new(limits);
    // Under the ceiling, plain zero bytes are an incomplete frame header,
    // which the decoder holds for more bytes rather than rejecting.
    decoder
        .push(&[0u8; 4])
        .unwrap_or_else(|err| panic!("four bytes under the ceiling: {err}"));
    let Err(err) = decoder.push(&vec![0u8; ceiling - 4 + 1]) else {
        panic!("bytes past the raw ceiling must be refused");
    };
    assert_eq!(err.code, PluginErrorCode::LimitExceeded, "{err}");
    let limit = err.limit().unwrap_or_else(|| panic!("typed limit: {err}"));
    assert_eq!(limit.limit, limits.bytes_limit);
    assert!(decoder.is_finished(), "the refusal is final");
}

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - Budget byte, chunk-size byte, then the stream bytes.
///
/// # Panics
///
/// When the decoder breaks an invariant.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let [selector, chunk, stream @ ..] = data else {
        return;
    };
    let limits = limits_for(*selector);
    let chunk = usize::from(*chunk) + 1;

    let whole = decode_execute_stream(stream, limits);

    let mut decoder = ExecuteStreamDecoder::new(limits);
    let mut pushed = Ok(());
    for piece in stream.chunks(chunk) {
        pushed = decoder.push(piece);
        if pushed.is_err() {
            break;
        }
    }
    let split = pushed.and_then(|()| decoder.finish());
    let streamed = stream_rows(stream, limits, chunk);

    match (&whole, &streamed) {
        (Ok(whole), Ok((rows, finished))) => {
            let expected: Vec<Vec<DbRow>> =
                whole.statements.iter().map(|s| s.rows.clone()).collect();
            assert_eq!(
                rows, &expected,
                "a streaming decoder must hand out every accepted row once, in order"
            );
            let mut stripped = whole.clone();
            for stmt in &mut stripped.statements {
                stmt.rows.clear();
            }
            assert_eq!(
                finished, &stripped,
                "a streaming decoder must finish with the reply minus its rows"
            );
        }
        (Err(_), Err(_)) => {}
        (Ok(_), Err(err)) => {
            panic!("one push accepted what a streaming decoder in chunks of {chunk} refused: {err}")
        }
        (Err(err), Ok(_)) => {
            panic!("a streaming decoder in chunks of {chunk} accepted what one push refused: {err}")
        }
    }

    check_relay(stream, limits, chunk, whole.as_ref().ok());
    if whole.is_ok() {
        check_meter(stream, limits, chunk);
    }

    match (whole, split) {
        (Ok(whole), Ok(split)) => {
            assert_eq!(whole, split, "chunked decode must agree with one push");
            if limits.max_rows > 0 {
                for (i, stmt) in whole.statements.iter().enumerate() {
                    assert!(
                        stmt.rows.len() <= usize::try_from(limits.max_rows).unwrap_or(usize::MAX),
                        "statement {i} returned {} rows over the cap {}",
                        stmt.rows.len(),
                        limits.max_rows
                    );
                }
            }
            let frames = encode_execute_stream(&whole).unwrap_or_else(|err| {
                panic!("an accepted reply must re-encode: {err}");
            });
            let again = decode_execute_stream(&frames, limits).unwrap_or_else(|err| {
                panic!("re-encoded frames must decode under the same budget: {err}");
            });
            assert_eq!(
                again, whole,
                "re-encoded frames must decode to the same reply"
            );
        }
        (Err(_), Err(_)) => {}
        (Ok(_), Err(err)) => panic!("one push accepted what chunks of {chunk} refused: {err}"),
        (Err(err), Ok(_)) => panic!("chunks of {chunk} accepted what one push refused: {err}"),
    }
}

/// Rows a streaming decoder fed `stream` in `chunk`-byte pieces hands out,
/// per statement, and the reply it finishes with.
///
/// # Arguments
///
/// * `stream` - The frame bytes.
/// * `limits` - Budget the decoder holds the stream to.
/// * `chunk` - Bytes per push.
///
/// # Errors
///
/// The decoder's refusal, from a push or from `finish`.
fn stream_rows(
    stream: &[u8],
    limits: ExecuteStreamLimits,
    chunk: usize,
) -> Result<(Vec<Vec<DbRow>>, ExecuteReply), PluginError> {
    let mut decoder = ExecuteStreamDecoder::streaming(limits);
    let mut rows: Vec<Vec<DbRow>> = Vec::new();
    for piece in stream.chunks(chunk) {
        let mut frames = Vec::new();
        decoder.push_frames(piece, &mut frames)?;
        for frame in frames {
            match frame {
                ExecuteStreamFrame::Statement { .. } => rows.push(Vec::new()),
                ExecuteStreamFrame::Rows(batch) => {
                    let Some(open) = rows.last_mut() else {
                        panic!("a streaming decoder handed out rows outside a statement");
                    };
                    open.extend(batch);
                }
                ExecuteStreamFrame::Head { .. }
                | ExecuteStreamFrame::End(_)
                | ExecuteStreamFrame::Err(_) => {}
            }
        }
    }
    Ok((rows, decoder.finish()?))
}

/// Checks the frame meter on an accepted `stream` fed in `chunk`-byte
/// pieces: after each piece it has reported exactly the widest frame among
/// those whose 8-byte header has arrived.
///
/// # Arguments
///
/// * `stream` - The frame bytes, which one push accepts.
/// * `limits` - Budget the stream is held to.
/// * `chunk` - Bytes per push.
///
/// # Panics
///
/// When the meter reports another length, or reports one late.
fn check_meter(stream: &[u8], limits: ExecuteStreamLimits, chunk: usize) {
    // (offset just past the header, frame length) of every frame.
    let mut frames = Vec::new();
    let mut at = 0usize;
    while let Some(words) = stream.get(at + 4..at + 8) {
        let mut count = [0u8; 4];
        count.copy_from_slice(words);
        let len = usize::try_from(u32::from_le_bytes(count)).unwrap_or(0) * 8 + 8;
        frames.push((at + 8, len));
        at += len;
    }
    let mut meter = ExecuteFrameMeter::new(limits);
    let mut widest = None;
    let mut fed = 0usize;
    for piece in stream.chunks(chunk) {
        widest = widest.max(meter.push(piece));
        fed += piece.len();
        let expected = frames
            .iter()
            .filter(|(header_end, _)| *header_end <= fed)
            .map(|(_, len)| u64::try_from(*len).unwrap_or(u64::MAX))
            .max();
        assert_eq!(widest, expected, "widest frame after {fed} bytes");
        let open = frames
            .iter()
            .find(|(header_end, len)| *header_end <= fed && header_end - 8 + len > fed)
            .map(|(_, len)| u64::try_from(*len).unwrap_or(u64::MAX));
        assert_eq!(meter.open_frame(), open, "open frame after {fed} bytes");
    }
}

/// Checks the relay against one push: fed `stream` in `chunk`-byte pieces,
/// it forwards a prefix of the input, and the forwarded bytes (ended with
/// the relay's `Err` frame when it failed) decode to `whole`, or fail when
/// `whole` is `None`.
///
/// # Arguments
///
/// * `stream` - The frame bytes.
/// * `limits` - Budget the relay holds the stream to.
/// * `chunk` - Bytes per push.
/// * `whole` - What one push decoded, when it accepted the stream.
///
/// # Panics
///
/// When the relay forwards bytes it did not receive, or what it forwards
/// does not decode to what one push decoded.
fn check_relay(
    stream: &[u8],
    limits: ExecuteStreamLimits,
    chunk: usize,
    whole: Option<&ExecuteReply>,
) {
    let mut relay = ExecuteStreamRelay::new(limits);
    let mut out = Vec::new();
    let mut failure = None;
    for piece in stream.chunks(chunk) {
        if let Err(err) = relay.push(piece, &mut out) {
            failure = Some(err);
            break;
        }
    }
    let failure = failure.or_else(|| relay.finish().err());
    assert!(
        stream.starts_with(&out),
        "a relay forwards only bytes it received, in order"
    );
    // What it forwarded is whole frames a fresh decoder accepts, so the
    // `Err` frame appended below starts at a frame boundary.
    let mut prefix = ExecuteStreamDecoder::streaming(limits);
    let mut frames = Vec::new();
    if let Err(err) = prefix.push_frames(&out, &mut frames) {
        panic!("the forwarded frames decode: {err}");
    }
    assert_eq!(
        prefix.consumed(),
        u64::try_from(out.len()).unwrap_or(u64::MAX),
        "a relay forwards whole frames only"
    );
    if let Some(err) = &failure {
        out.extend(
            encode_execute_stream_error(err)
                .unwrap_or_else(|err| panic!("an error frame encodes: {err}")),
        );
    }
    match (whole, decode_execute_stream(&out, limits)) {
        (Some(whole), Ok(relayed)) => {
            assert!(failure.is_none(), "a relay fails nothing one push accepts");
            assert_eq!(&relayed, whole, "relayed frames decode to the same reply");
        }
        (None, Err(_)) => {}
        (Some(_), Err(err)) => panic!("relayed frames of an accepted stream were refused: {err}"),
        (None, Ok(_)) => panic!("a relay in chunks of {chunk} passed a stream one push refuses"),
    }
}
