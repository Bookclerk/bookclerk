//! Canonical SQL batches for control-plane writes.
//!
//! Statements stay SQLite-shaped. Adapters lower them. This module does not
//! branch on engine identity.

use bookclerk_plugin_abi::{
    DbPlanStatementKind, DbResultSelection, DbRow, DbType, DbValue, ExecuteReply, ExecuteRequest,
    TypedDbStatement,
};

use crate::error::{LibraryError, Result};
use crate::store::LibraryStore;

/// Runs one host-authored canonical batch as a single transaction.
///
/// Production stores send the stamped envelope through [`crate::TypedAtomicExec`].
/// In-process tests execute it on the opened connection.
///
/// # Errors
///
/// Returns an error when typecheck, transport, or the engine rejects the batch.
pub(super) async fn execute_host_batch(
    store: &LibraryStore,
    req: ExecuteRequest,
) -> Result<ExecuteReply> {
    store.execute_host_batch(req).await
}

/// Execute-kind statement. Only `rowsAffected` is required.
pub(crate) fn exec(sql: &str, parameters: Vec<DbValue>) -> TypedDbStatement {
    TypedDbStatement {
        sql: sql.to_string(),
        parameters,
        kind: DbPlanStatementKind::Execute,
        max_rows: 0,
        result_selection: DbResultSelection::AffectedRows,
        parameter_sets: Vec::new(),
    }
}

/// Read-only `SELECT` that returns at most `max_rows` rows.
pub(crate) fn query(sql: &str, parameters: Vec<DbValue>, max_rows: u32) -> TypedDbStatement {
    TypedDbStatement {
        sql: sql.to_string(),
        parameters,
        kind: DbPlanStatementKind::Select,
        max_rows,
        result_selection: DbResultSelection::Rows,
        parameter_sets: Vec::new(),
    }
}

/// Text bind.
pub(crate) fn text(value: &str) -> DbValue {
    DbValue::Text(value.to_string())
}

/// Integer bind.
pub(crate) fn int(value: i64) -> DbValue {
    DbValue::Int64(value)
}

/// Integer bind, or NULL when the observation is missing.
pub(crate) fn int_opt(value: Option<i64>) -> DbValue {
    match value {
        Some(value) => DbValue::Int64(value),
        None => DbValue::Null(DbType::Int64),
    }
}

/// Text bind, or NULL when absent.
pub(crate) fn text_opt(value: Option<&str>) -> DbValue {
    match value {
        Some(value) => DbValue::Text(value.to_string()),
        None => DbValue::Null(DbType::Text),
    }
}

/// Blob bind.
pub(crate) fn blob(value: &[u8]) -> DbValue {
    DbValue::Bytes(value.to_vec())
}

/// Blob bind, or NULL when absent.
pub(crate) fn blob_opt(value: Option<&[u8]>) -> DbValue {
    match value {
        Some(value) => DbValue::Bytes(value.to_vec()),
        None => DbValue::Null(DbType::Bytes),
    }
}

/// Text cell at `index`, or an error when the cell is missing or not text.
pub(super) fn text_cell(row: &DbRow, index: usize) -> Result<String> {
    match row.values.get(index) {
        Some(DbValue::Text(value)) => Ok(value.clone()),
        Some(other) => Err(LibraryError::Other(anyhow::anyhow!(
            "expected text configuration cell, got {other:?}"
        ))),
        None => Err(LibraryError::Other(anyhow::anyhow!(
            "missing configuration result cell {index}"
        ))),
    }
}

/// First statement's affected-row count, or 0 when the reply is empty.
pub(crate) fn rows_affected(reply: &ExecuteReply, index: usize) -> u64 {
    reply
        .statements
        .get(index)
        .map(|stmt| stmt.rows_affected)
        .unwrap_or(0)
}

/// Rows from one statement.
pub(crate) fn rows(reply: &ExecuteReply, index: usize) -> &[DbRow] {
    reply
        .statements
        .get(index)
        .map(|stmt| stmt.rows.as_slice())
        .unwrap_or(&[])
}

/// Builds an [`ExecuteRequest`] with an empty hash (the host stamps it).
pub(crate) fn request(operation_id: &str, statements: Vec<TypedDbStatement>) -> ExecuteRequest {
    ExecuteRequest {
        operation_id: operation_id.to_string(),
        request_hash: String::new(),
        statements,
        deadline_unix_ms: 0,
    }
}

/// Words that may not follow the guarded clause at the top level of a
/// statement [`guarded`] rewrites: the guard is appended at the end, so
/// nothing may come after the `WHERE` it extends.
const UNGUARDABLE_WORDS: &[&str] = &[
    "RETURNING",
    "LIMIT",
    "ORDER",
    "GROUP",
    "HAVING",
    "UNION",
    "EXCEPT",
    "INTERSECT",
    "CONFLICT",
    "WITH",
];

/// A top-level word of a statement: where it starts and how it reads in
/// upper case.
struct TopWord {
    /// Byte offset of the word in the SQL.
    start: usize,
    /// The word in upper case.
    word: String,
}

/// The words of `sql` outside parentheses, string literals and quoted
/// identifiers, in order.
fn top_level_words(sql: &str) -> Vec<TopWord> {
    let bytes = sql.as_bytes();
    let mut words = Vec::new();
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\'' | b'"' => {
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == quote {
                        // A doubled quote is an escaped one.
                        if bytes.get(i + 1) == Some(&quote) {
                            i += 2;
                            continue;
                        }
                        break;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'(' => {
                depth += 1;
                i += 1;
            }
            b')' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                if depth == 0 {
                    words.push(TopWord {
                        start,
                        word: sql[start..i].to_ascii_uppercase(),
                    });
                }
            }
            _ => i += 1,
        }
    }
    words
}

/// `statement`, changed so it does nothing unless the SQL condition
/// `condition` (with its parameters `params`, bound after the statement's
/// own) holds when it runs: the condition joins the statement's top-level
/// `WHERE`, a statement without one gains it, and a one-row
/// `INSERT … VALUES (…)` becomes `INSERT … SELECT … WHERE`. A read
/// (`SELECT`) is returned as it is: it changes nothing.
///
/// For a batch whose writes, built by the same helpers as a local write,
/// must all land or none: each guarded write checks the same condition,
/// and the batch is one transaction, so they see the same answer as long
/// as no statement before them changes what the condition reads.
///
/// # Errors
///
/// [`LibraryError::Invalid`] for a statement this cannot guard (an
/// execute-many statement, a `WITH`, several `VALUES` rows, or a clause
/// such as `RETURNING` or `LIMIT` after the `WHERE`).
pub(crate) fn guarded(
    statement: TypedDbStatement,
    condition: &str,
    params: &[DbValue],
) -> Result<TypedDbStatement> {
    if matches!(statement.kind, DbPlanStatementKind::Select) {
        return Ok(statement);
    }
    let refuse = |why: &str| {
        Err(LibraryError::Invalid(format!(
            "cannot guard statement ({why}): {}",
            statement.sql
        )))
    };
    if !statement.parameter_sets.is_empty() {
        return refuse("execute-many");
    }
    let sql = statement.sql.trim_end();
    let words = top_level_words(sql);
    if let Some(word) = words
        .iter()
        .find(|w| UNGUARDABLE_WORDS.contains(&w.word.as_str()))
    {
        return refuse(&format!("top-level {}", word.word));
    }
    let Some(first) = words.first() else {
        return refuse("no statement");
    };
    let rewritten = match first.word.as_str() {
        "UPDATE" | "DELETE" | "INSERT" => {
            let values = words.iter().find(|w| w.word == "VALUES");
            match (first.word.as_str(), values) {
                ("INSERT", Some(values)) => {
                    let rest = sql[values.start + "VALUES".len()..].trim();
                    let inner = rest.strip_prefix('(').and_then(|r| r.strip_suffix(')'));
                    // One row: the parentheses must close only at the end.
                    let one_row = inner.is_some_and(balanced);
                    match inner {
                        Some(inner) if one_row => {
                            format!("{}SELECT {inner} WHERE {condition}", &sql[..values.start])
                        }
                        _ => return refuse("not one VALUES row"),
                    }
                }
                _ => match words.iter().rev().find(|w| w.word == "WHERE") {
                    Some(at) => {
                        let tail = &sql[at.start + "WHERE".len()..];
                        format!(
                            "{}WHERE ({}) AND ({condition})",
                            &sql[..at.start],
                            tail.trim()
                        )
                    }
                    None => format!("{sql} WHERE {condition}"),
                },
            }
        }
        _ => return refuse("not an insert, update or delete"),
    };
    let mut parameters = statement.parameters;
    parameters.extend(params.iter().cloned());
    Ok(TypedDbStatement {
        sql: rewritten,
        parameters,
        ..statement
    })
}

/// Whether every parenthesis in `sql` (outside literals) closes inside it
/// and none closes more than was opened.
fn balanced(sql: &str) -> bool {
    let mut depth = 0i64;
    let mut quote: Option<char> = None;
    for c in sql.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(c),
            (None, '(') => depth += 1,
            (None, ')') => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            (None, _) => {}
        }
    }
    depth == 0 && quote.is_none()
}

#[cfg(test)]
mod guard_tests {
    use super::*;

    fn cond() -> (&'static str, Vec<DbValue>) {
        ("EXISTS (SELECT 1 FROM t WHERE id = ?)", vec![int(9)])
    }

    #[test]
    fn an_update_keeps_its_own_condition_apart_from_the_guard() {
        let (c, p) = cond();
        let s = guarded(
            exec(
                "UPDATE a SET x = (SELECT y FROM b WHERE z = ?) WHERE k = ? OR j = ?",
                vec![int(1), int(2), int(3)],
            ),
            c,
            &p,
        )
        .unwrap();
        assert_eq!(
            s.sql,
            "UPDATE a SET x = (SELECT y FROM b WHERE z = ?) WHERE (k = ? OR j = ?) AND (EXISTS (SELECT 1 FROM t WHERE id = ?))"
        );
        assert_eq!(s.parameters, vec![int(1), int(2), int(3), int(9)]);
    }

    #[test]
    fn a_statement_without_a_where_gains_one() {
        let (c, p) = cond();
        let s = guarded(exec("UPDATE a SET x = 1", vec![]), c, &p).unwrap();
        assert_eq!(
            s.sql,
            "UPDATE a SET x = 1 WHERE EXISTS (SELECT 1 FROM t WHERE id = ?)"
        );
        let s = guarded(exec("INSERT INTO a (x) SELECT y FROM b", vec![]), c, &p).unwrap();
        assert_eq!(
            s.sql,
            "INSERT INTO a (x) SELECT y FROM b WHERE EXISTS (SELECT 1 FROM t WHERE id = ?)"
        );
    }

    #[test]
    fn one_values_row_becomes_a_select() {
        let (c, p) = cond();
        let s = guarded(
            exec(
                "INSERT OR IGNORE INTO a (x, y) VALUES (?, 'it''s (')",
                vec![int(1)],
            ),
            c,
            &p,
        )
        .unwrap();
        assert_eq!(
            s.sql,
            "INSERT OR IGNORE INTO a (x, y) SELECT ?, 'it''s (' WHERE EXISTS (SELECT 1 FROM t WHERE id = ?)"
        );
        assert_eq!(s.parameters, vec![int(1), int(9)]);
    }

    #[test]
    fn reads_pass_unchanged() {
        let (c, p) = cond();
        let q = query("SELECT 1 FROM a WHERE x = ?", vec![int(1)], 1);
        assert_eq!(guarded(q.clone(), c, &p).unwrap(), q);
    }

    #[test]
    fn shapes_it_cannot_guard_are_refused() {
        let (c, p) = cond();
        for sql in [
            "INSERT INTO a (x) VALUES (?), (?)",
            "UPDATE a SET x = 1 WHERE y = 2 RETURNING x",
            "DELETE FROM a WHERE x IN (SELECT x FROM b) LIMIT 3",
            "WITH q AS (SELECT 1) DELETE FROM a",
            "INSERT INTO a (x) SELECT 1 UNION SELECT 2",
            "INSERT INTO a (x) VALUES (?) ON CONFLICT (x) DO NOTHING",
            "SELECT",
        ] {
            assert!(guarded(exec(sql, vec![]), c, &p).is_err(), "{sql}");
        }
    }
}
