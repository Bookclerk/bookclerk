//! Shared oracle for the `observability_query_tables` fuzz target and the
//! `bookclerk-observability` corpus replay test
//! (`docs/adr/untrusted-input-fuzzing.md`).
//!
//! The input is the SQL an operator sends to `POST /api/observability/query`
//! (UTF-8, lossily decoded, capped at the ABI's SQL limit). Before the store
//! runs it, the node that took it asks the other replicas for their
//! unwritten rows of the tables
//! [`store_tables_read`](bookclerk_observability::query_tables::store_tables_read)
//! names. The invariant: every table the store itself reads for the query
//! (its own `referenced_tables`, the independent oracle) is among them, so
//! a query the store accepts never runs without another replica's rows.

use bookclerk_observability::query_tables::store_tables_read;
use bookclerk_plugin_abi::MAX_OBSERVABILITY_QUERY_SQL_BYTES;
use bookclerk_plugin_observability_store::query::referenced_tables;

/// Runs the invariant on one input.
///
/// # Panics
///
/// When a table the store reads is not asked for.
pub fn check(data: &[u8]) {
    let cap = usize::try_from(MAX_OBSERVABILITY_QUERY_SQL_BYTES).unwrap_or(usize::MAX);
    if data.len() > cap {
        return;
    }
    let sql = String::from_utf8_lossy(data);
    let asked = store_tables_read(&sql);
    if let Ok(tables) = referenced_tables(&sql) {
        for table in tables {
            assert!(
                asked.contains(&table.name()),
                "{sql:?} reads {} but the fan-out asks for {asked:?}",
                table.name()
            );
        }
    }
}
