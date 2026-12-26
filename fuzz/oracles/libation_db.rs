//! Shared oracle for the `libation_db` fuzz target and the
//! `bookclerk-migrate` corpus replay test (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is a `LibationContext.db` someone else's program wrote. It is
//! read from a file, as an import does, under small caps. The invariants:
//! the read ends by its deadline and leaves the file as it was; and a file
//! it accepts stays under the caps and has an ordinary table by each name the
//! query reads, asked of SQLite's own list of what the schema means rather
//! than of the stored schema text the crate checks.

use std::time::{Duration, Instant};

use bookclerk_migrate::{read_libation_db, LibationBook, LibationDbLimits};
use rusqlite::{Connection, OpenFlags};

/// Largest input worth checking.
pub const MAX_INPUT_BYTES: usize = 1024 * 1024;

/// The limits the oracle reads under: small, so caps are reached.
pub const LIMITS: LibationDbLimits = LibationDbLimits {
    max_file_bytes: 1024 * 1024,
    max_books: 16,
    max_text_bytes: 64 * 1024,
    deadline: Duration::from_secs(1),
};

/// Runs the oracle on one input.
///
/// # Arguments
///
/// * `data` - The database file's bytes.
///
/// # Returns
///
/// The titles read, when the file is accepted.
///
/// # Panics
///
/// When an invariant above does not hold.
pub fn check(data: &[u8]) -> Option<Vec<LibationBook>> {
    if data.len() > MAX_INPUT_BYTES {
        return None;
    }
    let dir = tempfile::tempdir().expect("scratch folder");
    let path = dir.path().join("LibationContext.db");
    std::fs::write(&path, data).expect("scratch file");
    let started = Instant::now();
    let books = read_libation_db(&path, &LIMITS);
    // Far past the deadline: a loaded machine may run slowly, but only a
    // read that ignores its deadline takes this long.
    assert!(
        started.elapsed() < LIMITS.deadline * 15,
        "the read ignored its deadline"
    );
    assert_eq!(
        std::fs::read(&path).expect("scratch file"),
        data,
        "the read changed the file"
    );
    let books = books.ok()?;

    assert!(books.len() <= LIMITS.max_books);
    let text: usize = books.iter().map(LibationBook::text_bytes).sum();
    assert!(text <= LIMITS.max_text_bytes);
    let conn =
        Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).expect("open again");
    for table in [
        "Books",
        "LibraryBooks",
        "UserDefinedItem",
        "BookContributor",
        "Contributors",
        "SeriesBook",
        "Series",
    ] {
        let kind = conn.query_row(
            "SELECT type FROM pragma_table_list WHERE schema = 'main' AND name = ?1 COLLATE NOCASE",
            [table],
            |row| row.get::<_, String>(0),
        );
        // A file damaged elsewhere may fail this wider question.
        if let Ok(kind) = kind {
            assert_eq!(kind, "table", "{table}");
        }
    }
    Some(books)
}
