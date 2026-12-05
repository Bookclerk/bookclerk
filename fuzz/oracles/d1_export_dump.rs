//! Shared oracle for the `d1_export_dump` fuzz target and the
//! `bookclerk-plugin-database-d1` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is a D1 export script, which the `d1` guest loads into a local
//! SQLite file for a consistent backup read. The invariants:
//!
//! - loading never panics, and a refusal names the refused action;
//! - whatever the verdict, the database holds no trigger, view or `_cf_`
//!   table, no other database is attached, and no virtual table exists:
//!   the authorizer stopped every action a D1 export never takes;
//! - an accepted script is valid UTF-8 and every object it left is a
//!   table or an index in `main`;
//! - loading the same script into a second empty database gives the same
//!   verdict and the same schema.

use bookclerk_plugin_database_d1::dump::{load_dump, DumpError};
use rusqlite::Connection;

/// Schema rows of `conn`, as `(type, name, sql)` in name order.
fn schema(conn: &Connection) -> Vec<(String, String, Option<String>)> {
    let mut stmt = conn
        .prepare("SELECT type, name, sql FROM sqlite_master ORDER BY type, name")
        .expect("schema query");
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .expect("schema rows")
        .collect::<Result<_, _>>()
        .expect("schema rows")
}

/// Loads `script` into a fresh in-memory database.
fn load(script: &str) -> (Connection, Result<(), DumpError>) {
    let mut conn = Connection::open_in_memory().expect("in-memory database");
    let verdict = load_dump(&mut conn, script);
    (conn, verdict)
}

/// Checks one input; panics when an invariant fails.
pub fn check(data: &[u8]) {
    let Ok(script) = std::str::from_utf8(data) else {
        return;
    };
    let (conn, verdict) = load(script);
    if let Err(DumpError::Refused(what)) = &verdict {
        assert!(!what.is_empty(), "a refusal names the action");
    }
    if verdict.is_ok() {
        assert!(
            conn.is_autocommit(),
            "an accepted dump left a transaction open"
        );
    }
    let objects = schema(&conn);
    for (kind, name, _) in &objects {
        assert!(
            kind == "table" || kind == "index",
            "{kind} `{name}` was created"
        );
        assert!(!name.starts_with("_cf_"), "`{name}` was created");
    }
    // SQLite's own table list says which tables are virtual (or a virtual
    // table's shadow tables); the schema text could name `VIRTUAL` in a
    // literal of an ordinary table. The pragmas run as statements, not as
    // `pragma_*` table-valued functions, so a dump table of that name
    // cannot shadow them.
    let kinds = pragma_column(&conn, "PRAGMA table_list", "type");
    assert!(
        !kinds.iter().any(|k| k == "virtual" || k == "shadow"),
        "a virtual table was created: {kinds:?}"
    );
    let databases = pragma_column(&conn, "PRAGMA database_list", "name");
    assert_eq!(
        databases.iter().filter(|n| *n != "temp").count(),
        1,
        "only `main` is attached: {databases:?}"
    );
    let temp: i64 = conn
        .query_row("SELECT COUNT(*) FROM temp.sqlite_master", [], |r| r.get(0))
        .expect("temp schema");
    assert_eq!(temp, 0, "nothing was created in `temp`");
    let (again, second) = load(script);
    assert_eq!(
        std::mem::discriminant(&verdict),
        std::mem::discriminant(&second),
        "deterministic verdict"
    );
    assert_eq!(objects, schema(&again), "deterministic schema");
}

/// The text values of column `column` in the rows a `PRAGMA` statement
/// returns.
fn pragma_column(conn: &Connection, pragma: &str, column: &str) -> Vec<String> {
    let mut stmt = conn.prepare(pragma).expect("pragma");
    let index = stmt.column_index(column).expect("pragma column");
    stmt.query_map([], |row| row.get::<_, String>(index))
        .expect("pragma rows")
        .collect::<Result<_, _>>()
        .expect("pragma values")
}
