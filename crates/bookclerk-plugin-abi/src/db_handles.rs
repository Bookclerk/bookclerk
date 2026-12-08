//! Snapshot and read-write transaction handles on an adapter session
//! (BookclerkSQL v2, `AdapterDatabaseSession.openSnapshot` /
//! `beginTransaction` / `commitTransaction` / `rollbackTransaction`).
//!
//! A handle is an opaque, unguessable id the adapter hands out. The host
//! never holds a transaction across calls itself: it holds the id, sends
//! batches through `executeOnHandle`, and ends the handle with a commit,
//! a rollback or `closeHandle`. The adapter ends a handle itself when its
//! lifetime passes. See `docs/plugins/sql-contract/v2.md`.
//!
//! This module holds the shapes both ends share: the begin options, the
//! lifetime policy and its clamping, and the validation the host applies to
//! a handle id an adapter answers with (an untrusted boundary, fuzzed by
//! `fuzz/fuzz_targets/db_handle_reply.rs`).

use std::time::Duration;

use crate::{PluginError, Result};

/// Lifetime a transaction gets when the caller asks for none (`0`): the
/// host policy's starting value, 2 seconds.
pub const DEFAULT_TRANSACTION_MILLIS: u32 = 2_000;

/// Longest transaction lifetime the host ever asks for, 10 seconds. A
/// transaction holds a connection (and on SQLite the one writer) for its
/// whole life, so it is kept short.
pub const HOST_MAX_TRANSACTION_MILLIS: u32 = 10_000;

/// Lifetime an ordinary snapshot gets when the caller asks for none (`0`),
/// 30 seconds.
pub const DEFAULT_SNAPSHOT_MILLIS: u32 = 30_000;

/// Longest ordinary snapshot lifetime the host asks for, 5 minutes. A long
/// snapshot holds back SQLite WAL checkpoints and PostgreSQL old row
/// versions. (Backup capture uses the separate maintenance read view.)
pub const HOST_MAX_SNAPSHOT_MILLIS: u32 = 300_000;

/// Handles one session of a first-party adapter may hold at once.
pub const FIRST_PARTY_MAX_SESSION_HANDLES: u32 = 8;

/// Handles open at once across every session of one first-party adapter
/// process.
pub const FIRST_PARTY_MAX_ADAPTER_HANDLES: u32 = 32;

/// Longest handle id, in bytes, the host accepts from an adapter.
pub const MAX_HANDLE_ID_BYTES: usize = 128;

/// Options of `AdapterDatabaseSession.openSnapshot`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SnapshotOptions {
    /// Requested lifetime in milliseconds; `0` means
    /// [`DEFAULT_SNAPSHOT_MILLIS`]. The adapter clamps it to its
    /// `maxSnapshotMillis`.
    pub lifetime_ms: u32,
}

/// Options of `AdapterDatabaseSession.beginTransaction`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransactionOptions {
    /// Requested lifetime in milliseconds; `0` means
    /// [`DEFAULT_TRANSACTION_MILLIS`]. The adapter clamps it to its
    /// `maxTransactionMillis`. The lifetime starts when the begin is
    /// received, so a wait for a connection or the writer counts against it.
    pub lifetime_ms: u32,
    /// Host operation name, for the adapter's logs only (never trusted for
    /// anything else). Empty when the caller gave none.
    pub label: String,
}

/// The lifetime an adapter grants a request.
///
/// # Arguments
///
/// * `requested_ms` - The caller's lifetime in milliseconds, `0` for the
///   default.
/// * `default_ms` - The lifetime `0` stands for.
/// * `max_ms` - The adapter's advertised ceiling (`0` means the handle kind
///   is not offered; the caller checks that first).
///
/// # Returns
///
/// `requested_ms` (or `default_ms` for `0`) clamped to `1..=max_ms`.
#[must_use]
pub fn granted_lifetime(requested_ms: u32, default_ms: u32, max_ms: u32) -> Duration {
    let wanted = if requested_ms == 0 {
        default_ms
    } else {
        requested_ms
    };
    Duration::from_millis(u64::from(wanted.min(max_ms).max(1)))
}

/// Checks a handle id an adapter answered with before the host keeps it.
///
/// A handle id is opaque, but it is echoed back into later calls and into
/// logs, so the host accepts only a short, printable token: 1 to
/// [`MAX_HANDLE_ID_BYTES`] bytes of ASCII letters, digits, `-`, `_`, `.` or
/// `:`.
///
/// # Errors
///
/// `internal` naming the problem when the id is empty, too long or holds
/// another byte. The adapter answered something no conforming adapter
/// sends, so the handle is not used.
pub fn validate_handle_id(id: &str) -> Result<()> {
    if id.is_empty() {
        return Err(PluginError::internal(
            "database adapter answered an empty handle id",
        ));
    }
    if id.len() > MAX_HANDLE_ID_BYTES {
        return Err(PluginError::internal(format!(
            "database adapter answered a handle id of {} bytes (at most {MAX_HANDLE_ID_BYTES})",
            id.len()
        )));
    }
    if let Some(bad) = id
        .bytes()
        .find(|b| !(b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':')))
    {
        return Err(PluginError::internal(format!(
            "database adapter answered a handle id holding byte 0x{bad:02x}"
        )));
    }
    Ok(())
}

/// Largest `DbUnitHandleReply` message, in bytes, the decoder reads: a
/// handle id and an error message, far below the scalar cap.
const MAX_HANDLE_REPLY_BYTES: usize = 64 * 1024;

/// Decodes an unpacked `DbUnitHandleReply` message the way the host reads
/// an adapter's answer to `openSnapshot`, `beginTransaction`,
/// `openReadView` or `openStagedUnit`, including the handle id check
/// ([`validate_handle_id`]).
///
/// # Arguments
///
/// * `bytes` - One unpacked Cap'n Proto message.
///
/// # Returns
///
/// The opened handle, or the adapter's (or the check's) error.
///
/// # Errors
///
/// `internal` when the message cannot be read, is larger than 64 KiB, or
/// names an unusable handle id; the adapter's own error otherwise.
pub fn decode_unit_handle_reply_bytes(bytes: &[u8]) -> Result<crate::DbUnitHandle> {
    if bytes.len() > MAX_HANDLE_REPLY_BYTES {
        return Err(PluginError::internal(
            "database adapter handle reply is larger than 64 KiB",
        ));
    }
    let mut slice = bytes;
    let reader = capnp::serialize::read_message_from_flat_slice(
        &mut slice,
        capnp::message::ReaderOptions::new(),
    )
    .map_err(crate::rpc::from_capnp)?;
    let root = reader
        .get_root::<crate::plugin_capnp::db_unit_handle_reply::Reader<'_>>()
        .map_err(crate::rpc::from_capnp)?;
    crate::db_rpc::read_unit_handle_reply(root)
}

/// Encodes a `DbUnitHandleReply` message, the inverse of
/// [`decode_unit_handle_reply_bytes`] (an adapter's answer).
///
/// # Arguments
///
/// * `reply` - The handle the adapter opened, or its refusal.
///
/// # Returns
///
/// The unpacked message bytes.
#[must_use]
pub fn encode_unit_handle_reply_bytes(reply: Result<crate::DbUnitHandle>) -> Vec<u8> {
    let mut message = capnp::message::Builder::new_default();
    crate::db_rpc::write_unit_handle_reply(
        message.init_root::<crate::plugin_capnp::db_unit_handle_reply::Builder<'_>>(),
        reply,
    );
    capnp::serialize::write_message_to_words(&message)
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;

    #[test]
    fn granted_lifetime_defaults_and_clamps() {
        assert_eq!(
            granted_lifetime(0, DEFAULT_TRANSACTION_MILLIS, HOST_MAX_TRANSACTION_MILLIS),
            Duration::from_secs(2)
        );
        assert_eq!(
            granted_lifetime(
                60_000,
                DEFAULT_TRANSACTION_MILLIS,
                HOST_MAX_TRANSACTION_MILLIS
            ),
            Duration::from_secs(10)
        );
        assert_eq!(granted_lifetime(5, 2_000, 10_000), Duration::from_millis(5));
        assert_eq!(granted_lifetime(0, 2_000, 1_000), Duration::from_secs(1));
    }

    #[test]
    fn handle_ids_must_be_short_printable_tokens() {
        validate_handle_id("txn:7b0c2f0e-5a1d-4c1e-9a43-0d8b1f9e2c11").expect("uuid id");
        assert!(validate_handle_id("").is_err());
        assert!(validate_handle_id(&"a".repeat(MAX_HANDLE_ID_BYTES + 1)).is_err());
        assert!(validate_handle_id(&"a".repeat(MAX_HANDLE_ID_BYTES)).is_ok());
        assert!(validate_handle_id("bad id").is_err());
        assert!(validate_handle_id("bad\nid").is_err());
        assert!(validate_handle_id("ünïcode").is_err());
    }

    #[test]
    fn handle_replies_round_trip_and_refuse_bad_ids() {
        let handle = crate::DbUnitHandle {
            id: "txn-1".into(),
            replaces_in_place: false,
        };
        let bytes = encode_unit_handle_reply_bytes(Ok(handle.clone()));
        assert_eq!(
            decode_unit_handle_reply_bytes(&bytes).expect("decodes"),
            handle
        );
        let bad = encode_unit_handle_reply_bytes(Ok(crate::DbUnitHandle {
            id: "has space".into(),
            replaces_in_place: false,
        }));
        assert!(decode_unit_handle_reply_bytes(&bad).is_err());
        let refused = encode_unit_handle_reply_bytes(Err(PluginError::transaction_aborted("busy")));
        let err = decode_unit_handle_reply_bytes(&refused).expect_err("refusal");
        assert_eq!(err.code, crate::PluginErrorCode::TransactionAborted);
        assert!(decode_unit_handle_reply_bytes(b"not a message").is_err());
    }
}
