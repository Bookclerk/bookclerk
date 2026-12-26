//! Reading `LibationContext.db`, a SQLite file someone else's program wrote.
//!
//! A SQLite file carries its own schema, and a crafted one can define `Books`
//! as a view, attach triggers, or name a virtual table, so that a plain
//! `SELECT` runs SQL of the file's choosing. [`read_libation_db`] therefore
//! treats the file as untrusted input. It opens it read-only with SQLite's
//! defensive settings, lets one fixed query run over ordinary tables and
//! nothing else, and stops at fixed sizes and a deadline.
//!
//! This is the one place the host opens a database itself. The jailed
//! database guest can't: it speaks the portable SQL contract, whose types
//! come from Bookclerk's own schema, and refuses a table that has none. The
//! `libation_db` fuzz target drives this same function.

use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::config::DbConfig;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit;
use rusqlite::{Connection, OpenFlags};

use crate::error::{MigrateError, Result};

/// The tables the query reads.
const TABLES: [&str; 7] = [
    "Books",
    "LibraryBooks",
    "UserDefinedItem",
    "BookContributor",
    "Contributors",
    "SeriesBook",
    "Series",
];

/// The SQL functions the queries call.
const FUNCTIONS: [&str; 4] = ["coalesce", "count", "group_concat", "like"];

/// Instructions SQLite runs between two looks at the clock.
const STEPS_PER_CHECK: i32 = 10_000;

/// Every title in the library that was not deleted, with its people and
/// first series.
const BOOKS_SQL: &str = r#"
    SELECT
        b.AudibleProductId AS asin,
        b.Title AS title,
        b.Subtitle AS subtitle,
        b.Locale AS locale,
        b.ContentType AS content_type,
        b.LengthInMinutes AS length_minutes,
        b.IsAbridged AS is_abridged,
        b.DatePublished AS date_published,
        lb.Account AS account,
        lb.DateAdded AS date_added,
        lb.IsDeleted AS is_deleted,
        COALESCE(udi.BookStatus, 0) AS book_status,
        udi.Tags AS tags,
        udi.Rating_OverallRating AS rating_overall,
        udi.Rating_PerformanceRating AS rating_performance,
        udi.Rating_StoryRating AS rating_story,
        udi.IsFinished AS is_finished,
        (
            SELECT GROUP_CONCAT(c.Name, ', ')
            FROM BookContributor bc
            JOIN Contributors c ON c.ContributorId = bc.ContributorId
            WHERE bc.BookId = b.BookId AND bc.Role = 1
        ) AS authors,
        (
            SELECT GROUP_CONCAT(c.Name, ', ')
            FROM BookContributor bc
            JOIN Contributors c ON c.ContributorId = bc.ContributorId
            WHERE bc.BookId = b.BookId AND bc.Role = 2
        ) AS narrators,
        (
            SELECT s.Name
            FROM SeriesBook sb
            JOIN Series s ON s.SeriesId = sb.SeriesId
            WHERE sb.BookId = b.BookId
            LIMIT 1
        ) AS series_name,
        (
            SELECT sb."Order"
            FROM SeriesBook sb
            WHERE sb.BookId = b.BookId
            LIMIT 1
        ) AS series_order,
        (
            SELECT s.AudibleSeriesId
            FROM SeriesBook sb
            JOIN Series s ON s.SeriesId = sb.SeriesId
            WHERE sb.BookId = b.BookId
            LIMIT 1
        ) AS series_asin
    FROM LibraryBooks lb
    JOIN Books b ON b.BookId = lb.BookId
    LEFT JOIN UserDefinedItem udi ON udi.BookId = b.BookId
    WHERE lb.IsDeleted = 0
"#;

/// How much of a Libation library is read before the import gives up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LibationDbLimits {
    /// Largest database file, in bytes.
    pub max_file_bytes: u64,
    /// Most titles.
    pub max_books: usize,
    /// Most bytes of text over all titles.
    pub max_text_bytes: usize,
    /// Longest the whole read may take.
    pub deadline: Duration,
}

impl LibationDbLimits {
    /// What an import uses: a 4 GiB file, 200,000 titles, 256 MiB of text and
    /// two minutes. A library of thousands of titles takes about a second.
    pub const DEFAULT: Self = Self {
        max_file_bytes: 4 * 1024 * 1024 * 1024,
        max_books: 200_000,
        max_text_bytes: 256 * 1024 * 1024,
        deadline: Duration::from_secs(120),
    };
}

/// One title of a classic Libation library.
#[derive(Debug, Clone, PartialEq)]
pub struct LibationBook {
    /// Audible product id (`AudibleProductId`); empty rows are skipped.
    pub asin: String,
    /// Classic `Books.Title` without the subtitle suffix.
    pub title: String,
    /// Classic subtitle; empty string when the column is null.
    pub subtitle: String,
    /// Marketplace locale (`us`, `uk`, …); defaults to `us` when missing.
    pub locale: String,
    /// Classic EF Core `ContentType` discriminant mapped via `content_kind_from_classic`.
    pub content_type: i64,
    /// Runtime in minutes from `LengthInMinutes`, when present.
    pub length_minutes: Option<i64>,
    /// True when classic `IsAbridged` is non-zero.
    pub is_abridged: bool,
    /// Classic publish date string; parsed when it is imported.
    pub date_published: Option<String>,
    /// Classic `LibraryBooks.Account` id used to look up the Bookclerk account.
    pub account: String,
    /// Classic `DateAdded` string used as `purchased_at` when parseable.
    pub date_added: Option<String>,
    /// Classic `UserDefinedItem.BookStatus` mapped onto the acquire status.
    pub book_status: i64,
    /// Operator tags from `UserDefinedItem.Tags`.
    pub tags: Option<String>,
    /// Overall star rating from classic `Rating_OverallRating`.
    pub rating_overall: Option<f32>,
    /// Narration/performance star rating from classic `Rating_PerformanceRating`.
    pub rating_performance: Option<f32>,
    /// Story star rating from classic `Rating_StoryRating`.
    pub rating_story: Option<f32>,
    /// True when classic `IsFinished` is non-zero.
    pub is_finished: bool,
    /// Comma-separated contributor names with classic role 1 (authors).
    pub authors: Option<String>,
    /// Comma-separated contributor names with classic role 2 (narrators).
    pub narrators: Option<String>,
    /// First linked series name, when the title belongs to a series.
    pub series_name: Option<String>,
    /// Classic series `Order` string; cleared for podcast parents on import.
    pub series_order: Option<String>,
    /// Audible series id (`AudibleSeriesId`) of the first linked series.
    pub series_asin: Option<String>,
}

impl LibationBook {
    /// Reads one row of [`BOOKS_SQL`].
    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            asin: row.get::<_, String>(0)?,
            title: row.get::<_, String>(1)?,
            subtitle: row.get::<_, String>(2).unwrap_or_default(),
            locale: row.get::<_, String>(3).unwrap_or_else(|_| "us".into()),
            content_type: row.get::<_, i64>(4).unwrap_or(1),
            length_minutes: row.get::<_, Option<i64>>(5)?,
            is_abridged: row.get::<_, i64>(6).unwrap_or(0) != 0,
            date_published: row.get::<_, Option<String>>(7)?,
            account: row.get::<_, String>(8)?,
            date_added: row.get::<_, Option<String>>(9)?,
            book_status: row.get::<_, i64>(11).unwrap_or(0),
            tags: row.get::<_, Option<String>>(12)?,
            rating_overall: row.get::<_, Option<f64>>(13)?.map(|v| v as f32),
            rating_performance: row.get::<_, Option<f64>>(14)?.map(|v| v as f32),
            rating_story: row.get::<_, Option<f64>>(15)?.map(|v| v as f32),
            is_finished: row.get::<_, i64>(16).unwrap_or(0) != 0,
            authors: row.get::<_, Option<String>>(17)?,
            narrators: row.get::<_, Option<String>>(18)?,
            series_name: row.get::<_, Option<String>>(19)?,
            series_order: row.get::<_, Option<String>>(20)?,
            series_asin: row.get::<_, Option<String>>(21)?,
        })
    }

    /// Bytes of text the title holds.
    #[must_use]
    pub fn text_bytes(&self) -> usize {
        [
            &self.asin,
            &self.title,
            &self.subtitle,
            &self.locale,
            &self.account,
        ]
        .into_iter()
        .chain(
            [
                &self.date_published,
                &self.date_added,
                &self.tags,
                &self.authors,
                &self.narrators,
                &self.series_name,
                &self.series_order,
                &self.series_asin,
            ]
            .into_iter()
            .flatten(),
        )
        .map(String::len)
        .sum()
    }
}

/// Reads the titles of a classic `LibationContext.db`.
///
/// # Arguments
///
/// * `path` - The database file. It is opened read-only.
/// * `limits` - When to give up.
///
/// # Errors
///
/// Returns [`MigrateError::Library`] when the file is not a Libation library,
/// is damaged, uses a view or a virtual table where Libation has a table, or
/// passes one of `limits`.
pub fn read_libation_db(path: &Path, limits: &LibationDbLimits) -> Result<Vec<LibationBook>> {
    let refuse = |what: &str| MigrateError::Library(format!("{}: {what}", path.display()));
    let metadata = std::fs::metadata(path).map_err(|err| {
        MigrateError::Library(format!("failed to open {}: {err}", path.display()))
    })?;
    if !metadata.is_file() {
        return Err(refuse("not a file"));
    }
    if metadata.len() > limits.max_file_bytes {
        return Err(refuse("too large for a Libation library"));
    }

    let conn = open_hardened(path, limits.deadline).map_err(|err| {
        MigrateError::Library(format!("failed to open {}: {err}", path.display()))
    })?;
    check_schema(&conn).map_err(|err| match err {
        SchemaError::Refused(what) => refuse(&what),
        SchemaError::Sqlite(err) => refuse(&format!("schema read failed: {err}")),
    })?;

    let failed = |err: rusqlite::Error| refuse(&format!("query failed: {err}"));
    let mut stmt = conn.prepare(BOOKS_SQL).map_err(failed)?;
    let mut rows = stmt.query([]).map_err(failed)?;
    let mut books = Vec::new();
    let mut text = 0usize;
    while let Some(row) = rows.next().map_err(failed)? {
        let book = LibationBook::from_row(row).map_err(failed)?;
        text = text.saturating_add(book.text_bytes());
        if books.len() >= limits.max_books || text > limits.max_text_bytes {
            return Err(refuse("holds more than a Libation library should"));
        }
        books.push(book);
    }
    Ok(books)
}

/// Opens `path` read-only so that nothing in the file decides what runs.
fn open_hardened(path: &Path, deadline: Duration) -> rusqlite::Result<Connection> {
    // Without `SQLITE_OPEN_URI` a path can't carry options.
    let mut conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    for (setting, value) in [
        (DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true),
        (DbConfig::SQLITE_DBCONFIG_TRUSTED_SCHEMA, false),
        (DbConfig::SQLITE_DBCONFIG_ENABLE_TRIGGER, false),
        (DbConfig::SQLITE_DBCONFIG_ENABLE_VIEW, false),
        (DbConfig::SQLITE_DBCONFIG_ENABLE_FTS3_TOKENIZER, false),
    ] {
        conn.set_db_config(setting, value)?;
    }
    for (limit, value) in [
        // One value or one table row.
        (Limit::SQLITE_LIMIT_LENGTH, 8 * 1024 * 1024),
        (Limit::SQLITE_LIMIT_SQL_LENGTH, 1024 * 1024),
        (Limit::SQLITE_LIMIT_COLUMN, 256),
        (Limit::SQLITE_LIMIT_EXPR_DEPTH, 64),
        (Limit::SQLITE_LIMIT_COMPOUND_SELECT, 4),
        (Limit::SQLITE_LIMIT_VDBE_OP, 25_000),
        (Limit::SQLITE_LIMIT_FUNCTION_ARG, 8),
        (Limit::SQLITE_LIMIT_ATTACHED, 0),
        (Limit::SQLITE_LIMIT_LIKE_PATTERN_LENGTH, 64),
        (Limit::SQLITE_LIMIT_VARIABLE_NUMBER, 8),
        (Limit::SQLITE_LIMIT_TRIGGER_DEPTH, 1),
        (Limit::SQLITE_LIMIT_WORKER_THREADS, 0),
    ] {
        conn.set_limit(limit, value)?;
    }
    // Set before the first read of the file, which happens in the pragmas.
    let until = Instant::now() + deadline;
    conn.progress_handler(STEPS_PER_CHECK, Some(move || Instant::now() >= until))?;
    // Check each page as it is read, and read it rather than map it: another
    // process cutting a mapped file short would kill this one.
    conn.execute_batch(
        "PRAGMA mmap_size = 0; PRAGMA cell_size_check = ON; PRAGMA query_only = ON;",
    )?;
    conn.authorizer(Some(authorize))?;
    Ok(conn)
}

/// Allows reading [`TABLES`] and the schema from the query itself, and
/// calling [`FUNCTIONS`]. A read a view or a trigger makes is refused.
fn authorize(context: AuthContext<'_>) -> Authorization {
    let known = |names: &[&str], name: &str| names.iter().any(|n| n.eq_ignore_ascii_case(name));
    let allowed = context.accessor.is_none()
        && match context.action {
            AuthAction::Select => true,
            AuthAction::Read { table_name, .. } => {
                known(&TABLES, table_name) || known(&["sqlite_master", "sqlite_schema"], table_name)
            }
            AuthAction::Function { function_name } => known(&FUNCTIONS, function_name),
            // SQLite's own enum: whatever else a statement could do, or a
            // later version adds, is refused.
            _ => false,
        };
    if allowed {
        Authorization::Allow
    } else {
        Authorization::Deny
    }
}

/// Why [`check_schema`] turned a file down.
enum SchemaError {
    /// The schema is not one Libation makes.
    Refused(String),
    /// The schema can't be read.
    Sqlite(rusqlite::Error),
}

impl From<rusqlite::Error> for SchemaError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Sqlite(err)
    }
}

/// Refuses a file with a virtual table, or with anything but a table by a
/// name the query reads.
fn check_schema(conn: &Connection) -> std::result::Result<(), SchemaError> {
    // The stored SQL decides what an object is, whatever its `type` column
    // says. Libation uses the word nowhere.
    let virtual_objects: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_schema WHERE sql LIKE '%virtual%'",
        [],
        |row| row.get(0),
    )?;
    if virtual_objects > 0 {
        return Err(SchemaError::Refused("holds a virtual table".into()));
    }
    let mut kind =
        conn.prepare("SELECT type FROM sqlite_schema WHERE name = ?1 COLLATE NOCASE LIMIT 2")?;
    for table in TABLES {
        let kinds = kind
            .query_map([table], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        match kinds.as_slice() {
            [] if table == TABLES[0] => {
                return Err(SchemaError::Refused(
                    "LibationContext.db has no Books table".into(),
                ))
            }
            [] => return Err(SchemaError::Refused(format!("has no {table} table"))),
            [kind] if kind == "table" => {}
            _ => return Err(SchemaError::Refused(format!("{table} is not a table"))),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tables, with the columns the query reads.
    const SCHEMA: &str = r#"
        CREATE TABLE Books (BookId INTEGER PRIMARY KEY, AudibleProductId TEXT, Title TEXT,
            Subtitle TEXT, Locale TEXT, ContentType INTEGER, LengthInMinutes INTEGER,
            IsAbridged INTEGER, DatePublished TEXT);
        CREATE TABLE LibraryBooks (BookId INTEGER PRIMARY KEY, Account TEXT, DateAdded TEXT,
            IsDeleted INTEGER);
        CREATE TABLE UserDefinedItem (BookId INTEGER PRIMARY KEY, BookStatus INTEGER, Tags TEXT,
            Rating_OverallRating REAL, Rating_PerformanceRating REAL, Rating_StoryRating REAL,
            IsFinished INTEGER);
        CREATE TABLE Contributors (ContributorId INTEGER PRIMARY KEY, Name TEXT);
        CREATE TABLE BookContributor (BookId INTEGER, ContributorId INTEGER, Role INTEGER);
        CREATE TABLE Series (SeriesId INTEGER PRIMARY KEY, AudibleSeriesId TEXT, Name TEXT);
        CREATE TABLE SeriesBook (SeriesId INTEGER, BookId INTEGER, "Order" TEXT);
        INSERT INTO Books VALUES (1, 'B1', 'One', '', 'us', 1, 60, 0, NULL);
        INSERT INTO Books VALUES (2, 'B2', 'Two', '', 'us', 1, 60, 0, NULL);
        INSERT INTO LibraryBooks VALUES (1, 'a', NULL, 0), (2, 'a', NULL, 0);
        INSERT INTO Contributors VALUES (1, 'Ann'), (2, 'Bob');
        INSERT INTO BookContributor VALUES (1, 1, 1), (1, 2, 1);
    "#;

    /// Reads a library after `sql` changed it.
    fn read(sql: &str, limits: &LibationDbLimits) -> Result<Vec<LibationBook>> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("LibationContext.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn.execute_batch(sql).unwrap();
        drop(conn);
        read_libation_db(&path, limits)
    }

    /// Why a library changed by `sql` is refused.
    fn refusal(sql: &str) -> String {
        read(sql, &LibationDbLimits::DEFAULT)
            .expect_err(sql)
            .to_string()
    }

    #[test]
    fn reads_a_plain_library() {
        let books = read("", &LibationDbLimits::DEFAULT).unwrap();
        assert_eq!(books.len(), 2);
        assert_eq!(books[0].authors.as_deref(), Some("Ann, Bob"));
    }

    #[test]
    fn refuses_a_view_by_a_table_name() {
        let endless = "CREATE VIEW Books AS
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n)
            SELECT i AS BookId, 'B' AS AudibleProductId FROM n;";
        let text = refusal(&format!("DROP TABLE Books; {endless}"));
        assert!(text.contains("Books is not a table"), "{text}");
    }

    #[test]
    fn refuses_a_view_whose_schema_row_says_table() {
        let text = refusal(
            "DROP TABLE Series;
             CREATE VIEW Series AS SELECT 1 AS SeriesId, 'x' AS AudibleSeriesId, Title AS Name
                 FROM Books;
             PRAGMA writable_schema = ON;
             UPDATE sqlite_schema SET type = 'table' WHERE name = 'Series';",
        );
        assert!(
            !text.contains("is not a table"),
            "past the first check: {text}"
        );
    }

    #[test]
    fn refuses_a_virtual_table() {
        let text = refusal("CREATE VIRTUAL TABLE extra USING fts5(a);");
        assert!(text.contains("virtual table"), "{text}");
    }

    #[test]
    fn a_missing_table_is_named() {
        assert!(refusal("DROP TABLE Books").contains("no Books table"));
        assert!(refusal("DROP TABLE SeriesBook").contains("no SeriesBook table"));
    }

    #[test]
    fn stops_at_each_limit() {
        let limits = LibationDbLimits::DEFAULT;
        let cases = [
            LibationDbLimits {
                max_file_bytes: 1024,
                ..limits
            },
            LibationDbLimits {
                max_books: 1,
                ..limits
            },
            LibationDbLimits {
                max_text_bytes: 10,
                ..limits
            },
        ];
        for limits in cases {
            assert!(read("", &limits).is_err(), "{limits:?}");
        }
        // A join over rows without an index takes far more than the deadline.
        let slow = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n LIMIT 30000)
            INSERT INTO BookContributor SELECT 1, 1, 1 FROM n;
            DROP TABLE Contributors;
            CREATE TABLE Contributors (ContributorId, Name TEXT);
            WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n LIMIT 30000)
            INSERT INTO Contributors SELECT 1, '' FROM n;";
        let started = Instant::now();
        let quick = LibationDbLimits {
            deadline: Duration::from_millis(200),
            ..limits
        };
        let text = read(slow, &quick).expect_err("slow").to_string();
        assert!(text.contains("interrupted"), "{text}");
        assert!(started.elapsed() < Duration::from_secs(30));
    }

    #[test]
    fn refuses_what_is_not_a_database_file() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_libation_db(dir.path(), &LibationDbLimits::DEFAULT).is_err());
        let path = dir.path().join("x.db");
        std::fs::write(
            &path,
            "not a database, but long enough to have a header".repeat(9),
        )
        .unwrap();
        assert!(read_libation_db(&path, &LibationDbLimits::DEFAULT).is_err());
    }

    #[test]
    fn the_connection_can_do_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch(SCHEMA)
            .unwrap();
        let conn = open_hardened(&path, Duration::from_secs(10)).unwrap();
        for sql in [
            "ATTACH ':memory:' AS other",
            "PRAGMA query_only = OFF",
            "SELECT load_extension('x')",
            "SELECT randomblob(8) FROM Books",
            "CREATE TEMP TABLE t (a)",
            "DELETE FROM Books",
            "SELECT * FROM pragma_database_list",
        ] {
            let refused = conn.prepare(sql).expect_err(sql).to_string();
            assert!(
                refused.contains("not authorized") || refused.contains("prohibited"),
                "{sql}: {refused}"
            );
        }
    }
}
