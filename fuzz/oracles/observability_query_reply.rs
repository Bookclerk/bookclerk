//! Shared oracle for the `observability_query_reply` fuzz target and the
//! `bookclerk-plugin-abi` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! Bytes 0 to 3 are the `maxRows` the host asked for (little endian); the
//! rest is an unpacked `ObservabilityQueryReply` message, a local store's
//! answer to `query`. [`checked_query_rows`] must accept rows exactly when
//! an independent reading agrees: 1 to 256 column names, each 1 to 256
//! bytes with no control character; a rows body of at most 480 KiB that
//! is a JSON array of arrays, the kept rows (at most `maxRows`, never more
//! than 10,000) each holding one scalar per column; and at most 512
//! omitted keys, each 1 to 1,024 printable ASCII bytes with no quote or
//! backslash, which it keeps unchanged. A kept answer has at
//! most that many rows, is marked truncated exactly when the store said
//! so or rows were dropped, and keeps no control character in a text cell
//! other than tab and newline. The reply round-trips through the codec.

use bookclerk_plugin_abi::observability::{
    checked_query_rows, decode_observability_query_reply_bytes,
    encode_observability_query_reply_bytes, QueryCell,
};

/// Largest input worth decoding; the RPC caps a reply below this.
pub const MAX_INPUT_BYTES: usize = 600 * 1024;

/// Column cap (`maxObservabilityQueryColumns`).
const COLUMNS: usize = 256;

/// Column name cap in bytes.
const COLUMN_BYTES: usize = 256;

/// Rows body cap in bytes (`maxObservabilityQueryReplyBytes`).
const BODY: usize = 491_520;

/// Row cap (`maxObservabilityQueryRows`).
const ROWS: u32 = 10_000;

/// Omitted key cap (`maxObservabilityQueryPagedOutKeys`).
const OMITTED: usize = 512;

/// Runs the invariants on one input.
///
/// # Panics
///
/// When an invariant breaks.
pub fn check(data: &[u8]) {
    if data.len() > MAX_INPUT_BYTES || data.len() < 4 {
        return;
    }
    let (head, message) = data.split_at(4);
    let mut le = [0u8; 4];
    le.copy_from_slice(head);
    let max_rows = u32::from_le_bytes(le);
    let Ok(reply) = decode_observability_query_reply_bytes(message) else {
        return;
    };
    let encoded = encode_observability_query_reply_bytes(&reply)
        .unwrap_or_else(|err| panic!("re-encode a decoded reply: {err}"));
    let again = decode_observability_query_reply_bytes(&encoded)
        .unwrap_or_else(|err| panic!("decode a re-encoded reply: {err}"));
    assert_eq!(again, reply, "reply does not round-trip");
    let Ok(rows) = reply else {
        return;
    };

    let cap = usize::try_from(max_rows.min(ROWS)).unwrap_or(0);
    let names_ok = !rows.columns.is_empty()
        && rows.columns.len() <= COLUMNS
        && rows.columns.iter().all(|name| {
            !name.is_empty() && name.len() <= COLUMN_BYTES && !name.chars().any(char::is_control)
        });
    let parsed = (rows.rows.len() <= BODY)
        .then(|| serde_json::from_slice::<serde_json::Value>(&rows.rows).ok())
        .flatten();
    let expected = names_ok
        && parsed.as_ref().is_some_and(|value| {
            value.as_array().is_some_and(|outer| {
                outer.iter().all(serde_json::Value::is_array)
                    && outer.iter().take(cap).all(|row| {
                        row.as_array().is_some_and(|cells| {
                            cells.len() == rows.columns.len()
                                && cells
                                    .iter()
                                    .all(|cell| !cell.is_array() && !cell.is_object())
                        })
                    })
            })
        });
    let expected = expected
        && rows.omitted_keys.len() <= OMITTED
        && rows.omitted_keys.iter().all(|k| {
            (1..=1024).contains(&k.len())
                && k.bytes()
                    .all(|b| (0x21..=0x7e).contains(&b) && b != b'"' && b != b'\\')
        });
    let checked = checked_query_rows(&rows, max_rows);
    assert_eq!(
        checked.is_ok(),
        expected,
        "acceptance disagrees: {checked:?}"
    );
    let Ok(checked) = checked else {
        return;
    };
    let total = parsed
        .as_ref()
        .and_then(serde_json::Value::as_array)
        .map_or(0, Vec::len);
    assert!(checked.rows.len() <= cap, "more rows than asked for");
    assert_eq!(
        checked.rows.len(),
        total.min(cap),
        "rows dropped within the cap"
    );
    assert_eq!(
        checked.truncated,
        rows.truncated || total > cap,
        "truncated flag wrong"
    );
    assert_eq!(checked.columns, rows.columns, "columns changed");
    assert_eq!(checked.omitted_keys, rows.omitted_keys, "keys changed");
    for row in &checked.rows {
        assert_eq!(row.len(), checked.columns.len(), "row width changed");
        for cell in row {
            if let QueryCell::Text(text) = cell {
                assert!(
                    !text
                        .chars()
                        .any(|c| c.is_control() && c != '\t' && c != '\n'),
                    "control character kept in a cell"
                );
            }
        }
    }
}
