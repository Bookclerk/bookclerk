//! Shared oracle for the `bridge_error` fuzz target and the
//! `bookclerk-workerd` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is the body of a failed bridge stream request (a fetched
//! file the isolate could not open), which the isolate writes. Invariants,
//! checked against an independent reading with `serde_json::Value`:
//!
//! 1. Whenever [`envelope_error`] returns an error, the body is a JSON
//!    object whose `error` is an object with a string `code`, a string
//!    `message` and a `details` that is absent, `null` or an object, and
//!    the error carries exactly those (the code read as the host reads a
//!    wire code).
//! 2. Every body that reading accepts is accepted once written out
//!    canonically (no duplicate keys).

use bookclerk_plugin_abi::PluginError;
use bookclerk_workerd::bridge_http::envelope_error;
use serde_json::Value;

/// Largest input worth checking; real error bodies are a few hundred bytes.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;

/// The error the independent reading finds in `value`, if any.
fn oracle_error(value: &Value) -> Option<PluginError> {
    let error = value.as_object()?.get("error")?.as_object()?;
    let code = error.get("code")?.as_str()?;
    let message = error.get("message")?.as_str()?;
    let details = match error.get("details") {
        None | Some(Value::Null) => None,
        Some(Value::Object(map)) => Some(map.clone()),
        Some(_) => return None,
    };
    let mut err = PluginError::from_wire(code, message);
    err.details = details;
    Some(err)
}

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - One bridge error body.
///
/// # Panics
///
/// When the parser disagrees with the oracle.
// Oracle code: encoding a `serde_json::Value` cannot fail, and a panic here is
// the finding, never an input the parser must tolerate.
#[allow(clippy::expect_used)]
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let value: Option<Value> = serde_json::from_slice(data).ok();
    let expected = value.as_ref().and_then(oracle_error);
    if let Some(parsed) = envelope_error(data) {
        assert_eq!(
            Some(&parsed),
            expected.as_ref(),
            "the parser accepted what the reading refuses"
        );
    }
    if let (Some(value), Some(_)) = (value.as_ref(), expected) {
        // The canonical bytes are judged by their own reading: writing a
        // float out and reading it back need not give the same last bit,
        // so the first reading's numbers are not the canonical ones.
        let canonical = serde_json::to_vec(value).expect("encode a JSON value");
        let reread: Value = serde_json::from_slice(&canonical).expect("read back a JSON value");
        assert_eq!(
            envelope_error(&canonical),
            oracle_error(&reread),
            "the parser refused a canonical envelope"
        );
    }
}
