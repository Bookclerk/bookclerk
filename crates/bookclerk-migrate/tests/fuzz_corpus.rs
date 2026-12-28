//! Replays the checked-in `libation_db` fuzz corpus in PR CI (no libFuzzer
//! required), so a database that once got SQL of its own past the reader
//! stays refused (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! `UPDATE_FUZZ_SEEDS=1` rewrites the generated seeds. A SQLite file records
//! the version that wrote it, so they are not compared byte for byte.
// Test code: a failed assertion or a missing corpus file is the test failing.
#![allow(clippy::missing_panics_doc, clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};

use rusqlite::Connection;

#[path = "../../../fuzz/oracles/libation_db.rs"]
mod libation_db_oracle;

/// A small library, its tables cut down to the columns the reader uses.
const LIBRARY: &str = r#"
    PRAGMA page_size = 512;
    CREATE TABLE Books (BookId INTEGER PRIMARY KEY, AudibleProductId, Title, Subtitle, Locale,
        ContentType, LengthInMinutes, IsAbridged, DatePublished);
    CREATE TABLE LibraryBooks (BookId INTEGER PRIMARY KEY, Account, DateAdded, IsDeleted);
    CREATE TABLE UserDefinedItem (BookId INTEGER PRIMARY KEY, BookStatus, Tags,
        Rating_OverallRating, Rating_PerformanceRating, Rating_StoryRating, IsFinished);
    CREATE TABLE Contributors (ContributorId INTEGER PRIMARY KEY, Name);
    CREATE TABLE BookContributor (BookId, ContributorId, Role);
    CREATE TABLE Series (SeriesId INTEGER PRIMARY KEY, AudibleSeriesId, Name);
    CREATE TABLE SeriesBook (SeriesId, BookId, "Order");
    INSERT INTO Books VALUES (1, 'B1', 'One', 'Sub', 'us', 1, 60, 0, '2024-01-01');
    INSERT INTO LibraryBooks VALUES (1, 'a', '2024-01-02 03:04:05', 0);
    INSERT INTO UserDefinedItem VALUES (1, 1, 'tag', 4.5, 5, 4, 1);
    INSERT INTO Contributors VALUES (1, 'Ann'), (2, 'Bob');
    INSERT INTO BookContributor VALUES (1, 1, 1), (1, 2, 2);
    INSERT INTO Series VALUES (1, 'S1', 'Saga');
    INSERT INTO SeriesBook VALUES (1, 1, '1');
"#;

/// Each generated seed and what it changes about [`LIBRARY`].
const SEEDS: [(&str, &str); 6] = [
    ("good.sqlite", ""),
    (
        "endless_view.sqlite",
        "DROP TABLE Books; CREATE VIEW Books AS
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n)
            SELECT i AS BookId, 'B' AS AudibleProductId, 'T' AS Title FROM n;",
    ),
    (
        "view_called_table.sqlite",
        "DROP TABLE Series; CREATE VIEW Series AS
            SELECT 1 AS SeriesId, 'x' AS AudibleSeriesId, Title AS Name FROM Books;
         PRAGMA writable_schema = ON;
         UPDATE sqlite_schema SET type = 'table' WHERE name = 'Series';",
    ),
    (
        "virtual_table.sqlite",
        "DROP TABLE Contributors;
         CREATE VIRTUAL TABLE Contributors USING fts5(ContributorId, Name);",
    ),
    (
        "generated_column.sqlite",
        "DROP TABLE Contributors;
         CREATE TABLE Contributors (ContributorId INTEGER PRIMARY KEY, x,
             Name AS (printf('%.*c', 90000000, 'a')));
         INSERT INTO Contributors (x) VALUES (1), (2);",
    ),
    (
        "trigger.sqlite",
        "CREATE TRIGGER t AFTER INSERT ON Books BEGIN DELETE FROM Series; END;",
    ),
];

/// `fuzz/corpus/libation_db`.
fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/libation_db")
}

/// Checks that each generated seed is there, and writes it first with
/// `UPDATE_FUZZ_SEEDS`.
fn check_seeds() {
    for (name, sql) in SEEDS {
        let path = corpus_dir().join(name);
        if std::env::var_os("UPDATE_FUZZ_SEEDS").is_some() {
            let _ = std::fs::remove_file(&path);
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(LIBRARY).unwrap();
            conn.execute_batch(sql).unwrap();
            conn.execute_batch("PRAGMA writable_schema = OFF; VACUUM;")
                .unwrap();
        }
        assert!(
            path.is_file(),
            "{name} is missing; rerun with UPDATE_FUZZ_SEEDS=1"
        );
    }
}

#[test]
fn fuzz_corpus_libation_db_holds_invariants() {
    // Here rather than in a test of its own, which could rewrite a file while
    // this one reads it.
    check_seeds();
    let mut files: Vec<PathBuf> = std::fs::read_dir(corpus_dir())
        .expect("fuzz corpus")
        .map(|entry| entry.expect("entry").path())
        .collect();
    files.sort();
    assert!(!files.is_empty(), "empty corpus");
    for path in files {
        let books = libation_db_oracle::check(&std::fs::read(&path).expect("read"));
        let name = path.file_name().expect("name").to_string_lossy();
        // A trigger does nothing to a read. The other seeds are refused.
        if name == "good.sqlite" || name == "trigger.sqlite" {
            let books = books.expect("accepted");
            assert_eq!(books.len(), 1, "{name}");
            assert_eq!(books[0].series_name.as_deref(), Some("Saga"));
        } else if SEEDS.iter().any(|(seed, _)| *seed == name) {
            assert_eq!(books, None, "{name}");
        }
    }
}
