//! Shared oracle for the `observability_store_query` fuzz target and the
//! `bookclerk-plugin-observability-store` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is the SQL an operator sends to `POST /api/observability/query`
//! (UTF-8, lossily decoded, capped at the ABI's SQL limit). The store first
//! reads which tables the query names ([`referenced_tables`]), then runs it
//! read-only ([`run`]). The invariants:
//!
//! - A query that `sqlparser` (the independent oracle) reads as one
//!   statement that is not a query, `EXPLAIN` of one or `DESCRIBE` is
//!   refused by [`run`]: no writes, DDL, `SET` or transactions.
//! - An answer has 1 to the ABI's column cap of named columns without
//!   control characters, and a rows body that is a JSON array of at most
//!   `max_rows` arrays, each as wide as the columns, within the reply cap.

use std::collections::BTreeMap;

use bookclerk_plugin_observability_store::query::{referenced_tables, run};
use bookclerk_plugin_observability_store::schema::Table;
use bookclerk_plugin_sdk::{
    MAX_OBSERVABILITY_QUERY_COLUMNS, MAX_OBSERVABILITY_QUERY_COLUMN_BYTES,
    MAX_OBSERVABILITY_QUERY_REPLY_BYTES, MAX_OBSERVABILITY_QUERY_SQL_BYTES,
};
use datafusion::arrow::record_batch::RecordBatch;
use datafusion::sql::sqlparser::ast::Statement;
use datafusion::sql::sqlparser::dialect::GenericDialect;
use datafusion::sql::sqlparser::parser::Parser;

/// Most rows each query may answer; small, so truncation is reached.
pub const MAX_ROWS: usize = 4;

/// Whether `statement` only reads: a query, `EXPLAIN` of a read (an
/// `EXPLAIN ANALYZE` runs its statement) or `DESCRIBE`.
fn only_reads(statement: &Statement) -> bool {
    match statement {
        Statement::Query(_) | Statement::ExplainTable { .. } => true,
        Statement::Explain { statement, .. } => only_reads(statement),
        _ => false,
    }
}

/// One empty batch per table, so every query plans against the real
/// schemas without reading a bucket.
fn empty_tables() -> BTreeMap<Table, Vec<RecordBatch>> {
    Table::ALL
        .into_iter()
        .map(|table| (table, vec![RecordBatch::new_empty(table.schema())]))
        .collect()
}

/// Runs the invariants on one input.
///
/// # Panics
///
/// When an invariant breaks.
pub fn check(data: &[u8]) {
    let cap = usize::try_from(MAX_OBSERVABILITY_QUERY_SQL_BYTES).unwrap_or(usize::MAX);
    if data.len() > cap {
        return;
    }
    let sql = String::from_utf8_lossy(data);
    let Ok(tables) = referenced_tables(&sql) else {
        return;
    };
    // The store hands `run` only the tables the query names.
    let mut all = empty_tables();
    all.retain(|table, _| tables.contains(table));
    #[allow(clippy::expect_used)] // A current-thread runtime only fails without OS resources.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("runtime");
    let answer = runtime.block_on(run(&sql, all, MAX_ROWS));
    if let Ok(statements) = Parser::parse_sql(&GenericDialect {}, &sql) {
        if let [statement] = statements.as_slice() {
            if !only_reads(statement) {
                assert!(answer.is_err(), "{sql:?} is not a read but ran");
            }
        }
    }
    let Ok(rows) = answer else {
        return;
    };
    let column_cap = usize::try_from(MAX_OBSERVABILITY_QUERY_COLUMNS).unwrap_or(usize::MAX);
    assert!(
        !rows.columns.is_empty() && rows.columns.len() <= column_cap,
        "{sql:?} answered {} columns",
        rows.columns.len()
    );
    for name in &rows.columns {
        assert!(!name.is_empty(), "{sql:?} answered an unnamed column");
        assert!(name.len() <= MAX_OBSERVABILITY_QUERY_COLUMN_BYTES);
        assert!(!name.chars().any(char::is_control), "{name:?}");
    }
    let reply_cap = usize::try_from(MAX_OBSERVABILITY_QUERY_REPLY_BYTES).unwrap_or(usize::MAX);
    assert!(rows.rows.len() <= reply_cap, "{sql:?} answered too much");
    #[allow(clippy::expect_used)] // The invariant under test: the body is JSON.
    let body: Vec<Vec<serde_json::Value>> =
        serde_json::from_slice(&rows.rows).expect("rows are a JSON array of arrays");
    assert!(
        body.len() <= MAX_ROWS,
        "{sql:?} answered {} rows",
        body.len()
    );
    for row in &body {
        assert_eq!(row.len(), rows.columns.len(), "{sql:?} row width");
    }
}
