//! Shared oracle for the `observability_hot_rows` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is four bytes of the `maxBytes` the asking node sent (little
//! endian), then a `hotRows` answer in the JSON form one shared node
//! publishes to another's queue. The answer comes from another node's
//! jailed store guest, so the asking node checks it again
//! ([`parse_hot_rows_json`]) before its own store reads the rows. The
//! invariants, against an independent reading of the decoded reply:
//!
//! - Bytes that are not a reply are refused.
//! - A `pagedOut` reply is accepted as paged out, naming no file; a
//!   `pagedOutFiles` reply exactly when its keys are as many and as spelled
//!   as keys to skip may be and hold at most `maxBytes`, and then with them
//!   unchanged; an `err` reply is refused with the store's message, cut to
//!   1,024 bytes with no control character.
//! - A `rows` reply is accepted exactly when it names each of `logs`,
//!   `spans` and `metrics` at most once and nothing else, every file is at
//!   least eight bytes that begin and end with `PAR1`, all files together
//!   and the keys to skip together hold at most `maxBytes` (never more than
//!   40 KiB), and it names at most 16 keys to skip, each 1 to 1,024
//!   printable ASCII bytes with no quote or backslash. An accepted answer
//!   carries the reply's tables and keys unchanged, and its JSON form fits
//!   a node queue message with room for the envelope (56 KiB of the
//!   64 KiB).

use bookclerk_plugin_abi::observability::{
    parse_hot_rows_json, CheckedHotRows, HotRowsError, OBSERVABILITY_STORE_TABLES,
};
use bookclerk_plugin_abi::{
    ObservabilityHotReply, MAX_OBSERVABILITY_HOT_ROWS_BYTES, MAX_OBSERVABILITY_MESSAGE_BYTES,
};

/// Whether the oracle's own reading accepts `keys`, their bytes aside.
fn keys_ok(keys: &[String]) -> bool {
    keys.len() <= 16
        && keys.iter().all(|k| {
            (1..=1024).contains(&k.len())
                && k.bytes()
                    .all(|b| (0x21..=0x7e).contains(&b) && b != b'"' && b != b'\\')
        })
}

/// Whether the oracle's own reading accepts the rows of `reply`.
fn accepts(reply: &bookclerk_plugin_abi::ObservabilityHotRows, max_bytes: u32) -> bool {
    let mut names: Vec<&str> = reply.tables.iter().map(|t| t.table.as_str()).collect();
    let all_known = names.iter().all(|n| OBSERVABILITY_STORE_TABLES.contains(n));
    names.sort_unstable();
    names.dedup();
    let distinct = names.len() == reply.tables.len();
    let parquet = reply.tables.iter().all(|t| {
        t.parquet.len() >= 8
            && &t.parquet[..4] == b"PAR1"
            && &t.parquet[t.parquet.len() - 4..] == b"PAR1"
    });
    let total: u64 = reply
        .tables
        .iter()
        .map(|t| t.parquet.len())
        .chain(reply.skip_keys.iter().map(String::len))
        .map(|n| u64::try_from(n).unwrap_or(u64::MAX))
        .fold(0, u64::saturating_add);
    let cap = u64::from(max_bytes.min(MAX_OBSERVABILITY_HOT_ROWS_BYTES));
    all_known && distinct && parquet && total <= cap && keys_ok(&reply.skip_keys)
}

/// Most bytes an accepted answer may take as JSON: a 64 KiB node queue
/// message less room for the envelope around it.
const MAX_ANSWER_JSON_BYTES: usize = 56 * 1024;

/// Runs the invariants on one input.
///
/// # Panics
///
/// When an invariant breaks.
pub fn check(data: &[u8]) {
    let Some((head, body)) = data.split_first_chunk::<4>() else {
        return;
    };
    let max_bytes = u32::from_le_bytes(*head);
    let checked = parse_hot_rows_json(body, max_bytes);
    let Ok(reply) = serde_json::from_slice::<ObservabilityHotReply>(body) else {
        assert!(checked.is_err(), "non-reply accepted: {checked:?}");
        return;
    };
    match reply {
        ObservabilityHotReply::PagedOut => {
            assert_eq!(checked, Ok(CheckedHotRows::PagedOut { keys: Vec::new() }));
        }
        ObservabilityHotReply::PagedOutFiles(files) => {
            let total: usize = files.keys.iter().map(String::len).sum();
            let cap = max_bytes.min(MAX_OBSERVABILITY_HOT_ROWS_BYTES);
            let fits = u32::try_from(total).is_ok_and(|total| total <= cap);
            if keys_ok(&files.keys) && fits {
                assert_eq!(checked, Ok(CheckedHotRows::PagedOut { keys: files.keys }));
            } else {
                assert!(checked.is_err(), "accepted files the oracle refuses");
            }
        }
        ObservabilityHotReply::Err(err) => {
            let Err(HotRowsError::Store(message)) = checked else {
                panic!("an error reply was not refused as one: {checked:?}");
            };
            let cap = usize::try_from(MAX_OBSERVABILITY_MESSAGE_BYTES).unwrap_or(usize::MAX);
            assert!(message.len() <= cap, "{message:?}");
            assert!(!message.chars().any(char::is_control), "{message:?}");
            assert!(err.message.is_empty() || !message.is_empty() || err.message.trim().is_empty());
        }
        ObservabilityHotReply::Rows(rows) => {
            if accepts(&rows, max_bytes) {
                let Ok(json) = serde_json::to_vec(&ObservabilityHotReply::Rows(rows.clone()))
                else {
                    panic!("an accepted answer does not encode");
                };
                assert!(
                    json.len() <= MAX_ANSWER_JSON_BYTES,
                    "an accepted answer takes {} bytes as JSON",
                    json.len()
                );
                assert_eq!(
                    checked,
                    Ok(CheckedHotRows::Rows {
                        tables: rows.tables,
                        skip_keys: rows.skip_keys,
                    })
                );
            } else {
                assert!(checked.is_err(), "accepted rows the oracle refuses");
            }
        }
    }
}
