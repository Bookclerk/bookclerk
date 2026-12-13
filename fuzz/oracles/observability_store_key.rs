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
//!   in `.parquet`, and its file name is five `-`-separated fields (two
//!   decimal times with the first not after the second, a hexadecimal
//!   writer, a decimal sequence and a decimal length, each read back to
//!   the same values), then optionally a sixth, the level: `c` (compacted)
//!   or `h` (hourly), followed by `p` for a merge not yet checked. No sixth
//!   field reads as a raw file.
//! - Only an object of exactly the named length counts as whole, so a
//!   short write is read by nothing; a pending merge is never whole, and
//!   covers nothing.
//! - An accepted name overlaps its own range and none entirely past it.
//! - A name the store would write (non-negative times) round-trips: the
//!   key [`file_key`] writes for it parses back to the same fields.
//! - Coverage ([`live_files`]): a file alone is read; a merged file of the
//!   same writer and hour covers a raw sibling numbered no higher, and a
//!   raw sibling numbered higher stays read.

use bookclerk_plugin_observability_store::files::{
    file_key, live_files, parse_key, pending_key, Coverage, HourRows, Level, HOUR_NS,
};
use bookclerk_plugin_observability_store::schema::Table;
use datafusion::arrow::record_batch::RecordBatch;

/// Longest key worth reading; buckets cap keys at 1 KiB.
pub const MAX_KEY_BYTES: usize = 1024;

/// Whether the key grammar admits `key`, read without [`parse_key`]: a
/// kept table's folder, then a last segment ending in `.parquet` whose
/// name is two decimal times (the first not after the second), a
/// hexadecimal writer, a decimal sequence and a decimal length, then
/// optionally one of the level suffixes.
fn admitted(key: &str) -> bool {
    let Some((folder, rest)) = key.split_once('/') else {
        return false;
    };
    if Table::from_name(folder).is_none() {
        return false;
    }
    let Some(file) = rest
        .rsplit('/')
        .next()
        .and_then(|file| file.strip_suffix(".parquet"))
    else {
        return false;
    };
    let fields: Vec<&str> = file.split('-').collect();
    let numbers = fields.len() >= 5
        && matches!(
            (
                fields[0].parse::<i64>(),
                fields[1].parse::<i64>(),
                u64::from_str_radix(fields[2], 16),
                fields[3].parse::<u64>(),
                fields[4].parse::<u64>(),
            ),
            (Ok(first), Ok(last), Ok(_), Ok(_), Ok(_)) if first <= last
        );
    numbers
        && match fields.len() {
            5 => true,
            6 => matches!(fields[5], "c" | "h" | "cp" | "hp"),
            _ => false,
        }
}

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
    let parsed = parse_key(&key);
    assert_eq!(
        parsed.is_some(),
        admitted(&key),
        "{key:?} admission disagrees with the key grammar"
    );
    let Some(name) = parsed else {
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
    assert!(matches!(fields.len(), 5 | 6), "{key:?} fields");
    let (level, pending) = match fields.get(5) {
        None => (Level::Raw, false),
        Some(&"c") => (Level::Compacted, false),
        Some(&"h") => (Level::Hourly, false),
        Some(&"cp") => (Level::Compacted, true),
        Some(&"hp") => (Level::Hourly, true),
        Some(other) => panic!("{key:?} accepted level {other:?}"),
    };
    assert_eq!(name.level, level, "{key:?} level");
    assert_eq!(name.pending, pending, "{key:?} pending");
    assert_eq!(
        fields[0].parse::<i64>().ok(),
        Some(name.first_ns),
        "{key:?}"
    );
    assert_eq!(fields[1].parse::<i64>().ok(), Some(name.last_ns), "{key:?}");
    assert_eq!(u64::from_str_radix(fields[2], 16).ok(), Some(name.writer));
    assert_eq!(fields[3].parse::<u64>().ok(), Some(name.seq), "{key:?}");
    assert_eq!(fields[4].parse::<u64>().ok(), Some(name.bytes), "{key:?}");
    if name.pending {
        // A pending merge is read by nothing and covers nothing.
        assert!(!name.is_complete(name.bytes), "{key:?} pending");
        let mut raw = name.clone();
        raw.pending = false;
        raw.level = Level::Raw;
        assert_eq!(
            live_files(&[name.clone(), raw]).covered,
            Vec::<usize>::new()
        );
        return;
    }
    // Only an object of exactly the named length is whole.
    assert!(name.is_complete(name.bytes), "{key:?}");
    if let Some(less) = name.bytes.checked_sub(1) {
        assert!(!name.is_complete(less), "{key:?} short");
    }
    if let Some(more) = name.bytes.checked_add(1) {
        assert!(!name.is_complete(more), "{key:?} long");
    }
    assert!(name.first_ns <= name.last_ns, "{key:?} range");
    // A file's rows end at `last_ns`, so the range up to just past it
    // overlaps, and one starting just past it doesn't. A file whose last
    // row is at `i64::MAX` has no exclusive end to ask about.
    if let Some(after) = name.last_ns.checked_add(1) {
        assert!(name.overlaps(name.first_ns, after), "{key:?}");
        assert!(!name.overlaps(after, after.saturating_add(1)), "{key:?}");
    }
    if name.first_ns >= 0 {
        let rows = HourRows {
            hour_ns: name.first_ns.div_euclid(HOUR_NS) * HOUR_NS,
            first_ns: name.first_ns,
            last_ns: name.last_ns,
            batch: RecordBatch::new_empty(name.table.schema()),
        };
        let written = file_key(
            name.table,
            &rows,
            name.writer,
            name.seq,
            name.level,
            name.bytes,
        );
        assert_eq!(
            parse_key(&written),
            Some(name.clone()),
            "{written:?} round trip"
        );
        // A merged file's pending key names the same file, pending.
        match (name.level, pending_key(&written)) {
            (Level::Raw, None) => {}
            (Level::Compacted | Level::Hourly, Some(held)) => {
                let mut expected = name.clone();
                expected.pending = true;
                assert_eq!(parse_key(&held), Some(expected), "{held:?}");
            }
            (level, held) => panic!("{written:?} at {level:?} pending key {held:?}"),
        }
    }
    check_coverage(&name);
}

/// Checks [`live_files`] on `name` alone and beside raw siblings.
fn check_coverage(name: &bookclerk_plugin_observability_store::files::FileName) {
    let alone = live_files(std::slice::from_ref(name));
    assert_eq!(
        alone,
        Coverage {
            live: vec![0],
            covered: vec![]
        }
    );
    let mut lower = name.clone();
    lower.level = Level::Raw;
    let mut higher = lower.clone();
    let Some(next) = name.seq.checked_add(1) else {
        return;
    };
    higher.seq = next;
    let coverage = live_files(&[name.clone(), lower, higher]);
    if name.level == Level::Raw {
        assert_eq!(coverage.covered, Vec::<usize>::new());
    } else {
        assert_eq!(coverage.live, vec![0, 2]);
        assert_eq!(coverage.covered, vec![1]);
    }
}
