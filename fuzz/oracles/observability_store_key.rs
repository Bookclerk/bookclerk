//! Shared oracle for the `observability_store_key` fuzz target and the
//! `bookclerk-plugin-observability-store` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is an object key a local observability store's `FILES` bucket
//! lists back (UTF-8, lossily decoded). The store trusts what
//! [`parse_key`] reads from it: the row range admits files to a query and
//! deletes them past retention, and the writer and sequence skip files a
//! query already holds in memory. The invariants, against an independent
//! reading of the key's last segment:
//!
//! - A key is accepted only when it starts with a kept table's folder, ends
//!   in `.parquet`, and its file name is exactly four `-`-separated fields:
//!   two decimal times with the first not after the second, a hexadecimal
//!   writer and a decimal sequence, each read back to the same values.
//! - An accepted name overlaps its own range and none entirely past it.
//! - A name the store would write (non-negative times) round-trips: the
//!   key [`file_key`] writes for it parses back to the same fields.

use bookclerk_plugin_observability_store::files::{file_key, parse_key, HourRows, HOUR_NS};
use bookclerk_plugin_observability_store::schema::Table;
use datafusion::arrow::record_batch::RecordBatch;

/// Longest key worth reading; buckets cap keys at 1 KiB.
pub const MAX_KEY_BYTES: usize = 1024;

/// Runs the invariants on one input.
///
/// # Panics
///
/// When an invariant breaks.
pub fn check(data: &[u8]) {
    if data.len() > MAX_KEY_BYTES {
        return;
    }
    let key = String::from_utf8_lossy(data);
    let Some(name) = parse_key(&key) else {
        return;
    };
    let (folder, _) = key.split_once('/').expect("an accepted key has a folder");
    assert_eq!(Table::from_name(folder), Some(name.table), "{key:?} table");
    let file = key
        .rsplit('/')
        .next()
        .and_then(|file| file.strip_suffix(".parquet"))
        .expect("an accepted key ends in .parquet");
    let fields: Vec<&str> = file.split('-').collect();
    assert_eq!(fields.len(), 4, "{key:?} fields");
    assert_eq!(
        fields[0].parse::<i64>().ok(),
        Some(name.first_ns),
        "{key:?}"
    );
    assert_eq!(fields[1].parse::<i64>().ok(), Some(name.last_ns), "{key:?}");
    assert_eq!(u64::from_str_radix(fields[2], 16).ok(), Some(name.writer));
    assert_eq!(fields[3].parse::<u64>().ok(), Some(name.seq), "{key:?}");
    assert!(name.first_ns <= name.last_ns, "{key:?} range");
    assert!(name.overlaps(name.first_ns, name.last_ns.saturating_add(1)));
    if let Some(after) = name.last_ns.checked_add(1) {
        assert!(!name.overlaps(after, after.saturating_add(1)), "{key:?}");
    }
    if name.first_ns >= 0 {
        let rows = HourRows {
            hour_ns: name.first_ns.div_euclid(HOUR_NS) * HOUR_NS,
            first_ns: name.first_ns,
            last_ns: name.last_ns,
            batch: RecordBatch::new_empty(name.table.schema()),
        };
        let written = file_key(name.table, &rows, name.writer, name.seq);
        assert_eq!(parse_key(&written), Some(name), "{written:?} round trip");
    }
}
