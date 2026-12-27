//! Shared oracle for the `observability_store_file` fuzz target and the
//! `bookclerk-plugin-observability-store` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! Byte 0 picks the table (`logs`, `spans`, `metrics`, modulo three); the
//! rest is a file a local observability store downloads from its `FILES`
//! bucket and decodes for a query. [`read_parquet`] must refuse the file
//! (also one whose page headers declare more than its decoded budget,
//! before it reserves that much) or hand back batches that hold no more
//! than the budget, carry exactly the table's columns, whose time
//! column the range filter reads, and that the store can write back: a
//! written copy reads back to the same rows and writes the same bytes again.
//! The page check is held to the Parquet crate's own page reader: the
//! pages of an accepted file decompress to no more than its headers
//! declared and hold no more rows than they declared, a page check held one byte short of its largest row group
//! refuses it, and no accepted row group declares more than the fixed
//! [`MAX_ROW_GROUP_DECODED_BYTES`]. A read with half the budget its rows
//! take is refused, never overrun.

use bookclerk_plugin_observability_store::files::{
    declared_pages, filter_range, read_parquet, reader_page_bytes, write_parquet, FileError,
    MAX_ROW_GROUP_DECODED_BYTES,
};
use bookclerk_plugin_observability_store::pages::MAX_FILE_ROWS;
use bookclerk_plugin_observability_store::schema::Table;
use bytes::Bytes;

/// Largest input worth decoding; a query reads at most 64 MiB of files, and
/// a small file already reaches every decoder path.
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;

/// Decoded bytes one read may hold here: small enough that a file which
/// declares huge pages is refused rather than run the fuzzer out of
/// memory.
pub const DECODED_BUDGET: usize = 64 * 1024 * 1024;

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
    let mut left = DECODED_BUDGET;
    let Ok(batches) = read_parquet(
        table,
        "fuzz.parquet",
        Bytes::copy_from_slice(file),
        &mut left,
    ) else {
        return;
    };
    let held: usize = batches.iter().map(|b| b.get_array_memory_size()).sum();
    assert!(held <= DECODED_BUDGET, "an accepted file fits its budget");
    let bytes = Bytes::copy_from_slice(file);
    let declared =
        declared_pages(&bytes, DECODED_BUDGET).expect("an accepted file passes its page check");
    if let Some(real) = reader_page_bytes(&bytes) {
        assert!(
            real <= declared.total_bytes,
            "pages decompress to {real} bytes, past the {} declared",
            declared.total_bytes
        );
    }
    assert!(
        declared.row_group_bytes <= MAX_ROW_GROUP_DECODED_BYTES,
        "an accepted row group declares {} bytes",
        declared.row_group_bytes
    );
    let rows: usize = batches.iter().map(|b| b.num_rows()).sum();
    assert!(
        rows <= declared.rows && declared.rows <= MAX_FILE_ROWS,
        "{rows} rows read, {} declared",
        declared.rows
    );
    if let Some(short) = declared.row_group_bytes.checked_sub(1) {
        assert!(
            matches!(declared_pages(&bytes, short), Err(FileError::Pages(_))),
            "a limit short of the declared pages is refused before decoding"
        );
    }
    let half = held / 2;
    let mut left = half;
    if let Ok(fewer) = read_parquet(table, "half.parquet", bytes, &mut left) {
        let held: usize = fewer.iter().map(|b| b.get_array_memory_size()).sum();
        assert!(held <= half, "an accepted file fits its budget");
    }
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
        let again = read_parquet(
            table,
            "again.parquet",
            Bytes::from(written.clone()),
            &mut DECODED_BUDGET.clone(),
        )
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
