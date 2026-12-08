//! Shared oracle for the `commitTransaction` reply decoder in the
//! `abi_decode` fuzz target and the `bookclerk-plugin-abi` corpus replay
//! test (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The host must never read an ambiguous commit answer as a confirmed one.
//! The oracle re-reads the same bytes with the plain generated readers and
//! its own classification, then checks one direction:
//!
//! - a decoded success came from a readable `ok` member;
//! - a decoded error other than `outcome_unknown` came from a readable
//!   `err` member whose code is an ABI error code.
//!
//! Anything the oracle cannot read (framing, traversal budget) only allows
//! `outcome_unknown` or a framing error, never a success or a typed abort.

use bookclerk_plugin_abi::plugin_capnp::{adapter_database_session, empty_reply};
use bookclerk_plugin_abi::{decode_commit_reply_bytes, PluginErrorCode};

/// What the oracle reads in a commit answer.
#[derive(Debug, PartialEq, Eq)]
enum Read {
    /// A readable `ok` member.
    Committed,
    /// A readable `err` member whose code is an ABI error code.
    Typed,
    /// Anything else: no result, an unknown member, an unreadable error or
    /// a code outside the ABI (empty included).
    Unclear,
    /// Framing the decoder refuses before reading any answer: more than one
    /// segment.
    Refused,
}

/// Classifies `bytes` with the generated readers alone.
fn read(bytes: &[u8]) -> Read {
    let mut opts = capnp::message::ReaderOptions::new();
    opts.traversal_limit_in_words(Some(bytes.len() / 8 + 16));
    // `read_message` copies into aligned segments: the fuzz input after its
    // selector byte is not word-aligned.
    // The decoder takes single-segment messages only; the first word's low
    // half is the segment count minus one.
    if bytes.len() >= 4 && bytes[..4] != [0, 0, 0, 0] {
        return Read::Refused;
    }
    let Ok(message) = capnp::serialize::read_message(&mut &bytes[..], opts) else {
        return Read::Unclear;
    };
    let Ok(root) =
        message.get_root::<adapter_database_session::commit_transaction_results::Reader<'_>>()
    else {
        return Read::Unclear;
    };
    if !root.has_result() {
        return Read::Unclear;
    }
    let Ok(result) = root.get_result() else {
        return Read::Unclear;
    };
    match result.which() {
        Ok(empty_reply::Ok(())) => Read::Committed,
        Ok(empty_reply::Err(Ok(err))) => match err.get_code().ok().and_then(|c| c.to_str().ok()) {
            Some(code) if PluginErrorCode::from_wire(code) != PluginErrorCode::Unknown => {
                Read::Typed
            }
            _ => Read::Unclear,
        },
        Ok(empty_reply::Err(Err(_))) | Err(_) => Read::Unclear,
    }
}

/// Checks the decoder against the oracle's reading of `bytes`.
pub fn check(bytes: &[u8]) {
    let seen = read(bytes);
    match decode_commit_reply_bytes(bytes) {
        Ok(()) => assert_eq!(seen, Read::Committed, "a commit read as done must be done"),
        Err(err) if err.code == PluginErrorCode::OutcomeUnknown => {}
        Err(err)
            if err.code == PluginErrorCode::InvalidParams
                && matches!(seen, Read::Unclear | Read::Refused) =>
        {
            // A framing refusal: the host never saw an answer at all.
        }
        Err(err) => assert_eq!(
            seen,
            Read::Typed,
            "a typed commit error ({:?}) needs a readable error with a code",
            err.code
        ),
    }
}
