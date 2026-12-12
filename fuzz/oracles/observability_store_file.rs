//! Shared oracle for the `observability_store_file` fuzz target and the
//! `bookclerk-plugin-observability-store` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! Byte 0 picks the table (`logs`, `spans`, `metrics`, modulo three); the
//! rest is a file a local observability store downloads from its `FILES`
//! bucket and decodes for a query. [`read_parquet`] must refuse the file or
//! hand back batches that carry exactly the table's columns, whose time
//! column the range filter reads, and that the store can write back: a
//! written copy reads back to the same rows and writes the same bytes again.

use bookclerk_plugin_observability_store::files::{filter_range, read_parquet, write_parquet};
use bookclerk_plugin_observability_store::schema::Table;
use bytes::Bytes;

/// Largest input worth decoding; a query reads at most 64 MiB of files, and
/// a small file already reaches every decoder path.
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;

/// Runs the invariants on one input.
///
/// # Panics
///
/// When an invariant breaks.
pub fn check(data: &[u8]) {
    let Some((&pick, file)) = data.split_first() else {
        return;
    };
    if data.len() > MAX_INPUT_BYTES {
        return;
    }
    let table = Table::ALL[usize::from(pick) % Table::ALL.len()];
    let Ok(batches) = read_parquet(table, "fuzz.parquet", Bytes::copy_from_slice(file)) else {
        return;
    };
    let schema = table.schema();
    for batch in &batches {
        assert_eq!(
            batch.schema().fields(),
            schema.fields(),
            "an accepted file has the table's columns"
        );
        let kept = filter_range(table, batch, i64::MIN, i64::MAX)
            .expect("an accepted batch has a readable time column");
        assert!(kept.num_rows() <= batch.num_rows());
        let written = write_parquet(batch).expect("an accepted batch writes back");
        let again = read_parquet(table, "again.parquet", Bytes::from(written.clone()))
            .expect("a written file reads back");
        let rows: usize = again.iter().map(|b| b.num_rows()).sum();
        assert_eq!(rows, batch.num_rows(), "a round trip keeps every row");
        for back in &again {
            let rewritten = write_parquet(back).expect("a read-back batch writes");
            if again.len() == 1 {
                assert_eq!(rewritten, written, "a round trip keeps every value");
            }
        }
    }
}
