//! Shared oracle for the `observability_reply` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! Bytes 0 to 3 are the batch's record count (little endian); the rest is
//! an unpacked `ObservabilityReply` message, an observability destination's
//! answer to `logs`, `traces` or `metrics`. [`outcome_after_reply`] must
//! deliver exactly the `ok` arm; refuse at most the batch's record count on
//! a partial success and never retry it; retry exactly a `retry` arm and the
//! `unavailable`, `rate_limited`, `deadline_exceeded` and `cancelled` errors,
//! waiting only when the platform gave a non-zero wait and never past five
//! minutes; and cut every message to at most 1,024 bytes that are a prefix of
//! the full text with control characters blanked. The reply round-trips
//! through the codec.

use std::time::Duration;

use bookclerk_plugin_abi::observability::{
    decode_observability_reply_bytes, encode_observability_reply_bytes, outcome_after_reply,
    BatchDecision,
};
use bookclerk_plugin_abi::{ObservabilityOutcome, PluginErrorCode};

/// Largest input worth decoding; the RPC caps a reply far below this.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;

/// Message cap in bytes (`maxObservabilityMessageBytes`).
const MESSAGE: usize = 1_024;

/// Longest wait the host honours (`maxObservabilityRetryAfterMs`).
const WAIT: Duration = Duration::from_secs(300);

/// `text` with control characters blanked, restated.
fn blanked(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// Asserts `cut` is the longest prefix of `full` (blanked) within the cap.
fn assert_cut(cut: &str, full: &str) {
    let clean = blanked(full);
    assert!(cut.len() <= MESSAGE, "message over the cap");
    assert!(
        clean.starts_with(cut),
        "message is not a prefix of the text"
    );
    assert!(!cut.chars().any(char::is_control), "control character kept");
    if cut.len() < clean.len() {
        let next = clean[cut.len()..].chars().next().map_or(0, char::len_utf8);
        assert!(cut.len() + next > MESSAGE, "message cut short of the cap");
    }
}

/// Runs the invariants on one input.
///
/// # Panics
///
/// When an invariant breaks.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES || data.len() < 4 {
        return;
    }
    let (count, message) = data.split_at(4);
    let mut le = [0u8; 4];
    le.copy_from_slice(count);
    let records = u32::from_le_bytes(le);
    let Ok(reply) = decode_observability_reply_bytes(message) else {
        return;
    };

    let encoded = encode_observability_reply_bytes(&reply)
        .unwrap_or_else(|err| panic!("re-encode a decoded reply: {err}"));
    let again = decode_observability_reply_bytes(&encoded)
        .unwrap_or_else(|err| panic!("decode a re-encoded reply: {err}"));
    assert_eq!(again, reply, "reply does not round-trip");

    let decision = outcome_after_reply(&reply, records);
    match (&reply, &decision) {
        (Ok(ObservabilityOutcome::Ok), BatchDecision::Delivered) => {}
        (
            Ok(ObservabilityOutcome::Partial(partial)),
            BatchDecision::Partial { rejected, message },
        ) => {
            assert_eq!(*rejected, partial.rejected_records.min(u64::from(records)));
            assert_cut(message, partial.message.as_deref().unwrap_or_default());
        }
        (Ok(ObservabilityOutcome::Retry(retry)), BatchDecision::Retry { after, message }) => {
            match retry.retry_after_ms.filter(|ms| *ms > 0) {
                None => assert_eq!(*after, None, "a wait the platform did not give"),
                Some(ms) => assert_eq!(
                    *after,
                    Some(Duration::from_millis(u64::from(ms)).min(WAIT)),
                    "wait not the platform's, capped"
                ),
            }
            assert_cut(message, retry.message.as_deref().unwrap_or_default());
        }
        (Ok(ObservabilityOutcome::Failed(text)), BatchDecision::Failed { message }) => {
            assert_cut(message, text);
        }
        (Err(err), BatchDecision::Retry { after, message }) => {
            assert!(
                matches!(
                    err.code,
                    PluginErrorCode::Unavailable
                        | PluginErrorCode::RateLimited
                        | PluginErrorCode::DeadlineExceeded
                        | PluginErrorCode::Cancelled
                ),
                "retried a {:?} error",
                err.code
            );
            assert!(after.is_none_or(|wait| wait > Duration::ZERO && wait <= WAIT));
            assert_cut(message, &err.message);
        }
        (Err(err), BatchDecision::Failed { message }) => {
            assert!(
                !matches!(
                    err.code,
                    PluginErrorCode::Unavailable
                        | PluginErrorCode::RateLimited
                        | PluginErrorCode::DeadlineExceeded
                        | PluginErrorCode::Cancelled
                ),
                "failed a passing {:?} error",
                err.code
            );
            assert_cut(message, &format!("{}: {}", err.code.as_str(), err.message));
        }
        (reply, decision) => panic!("{reply:?} became {decision:?}"),
    }
}
