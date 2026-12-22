//! Physical lowering of execute-many `INSERT` statements to multi-row
//! `INSERT` chunks (the `bulkInsert` acceleration).
//!
//! An execute-many statement means the same as running its SQL once per
//! parameter set ([`bookclerk_plugin_abi::db_execute_many`]). When the
//! lowered SQL is a plain single-row `INSERT … VALUES (?, …)` (optionally
//! `ON CONFLICT … DO NOTHING`, or SQLite's `INSERT OR IGNORE`), whose
//! `VALUES` row holds nothing but its placeholders in order, the executor
//! sends the sets as multi-row `INSERT` statements of up to
//! [`MAX_BULK_ROWS`] rows instead of one statement per set. Every other
//! statement runs once per set on the same prepared SQL.
//!
//! Both forms mean the same thing on SQLite and PostgreSQL for these shapes:
//! rows are inserted in order, `DO NOTHING` / `OR IGNORE` skip a conflicting
//! row (including one that conflicts with an earlier row of the same
//! chunk), a failure aborts the batch, and the engines' row triggers fire
//! per row. `DO UPDATE` is excluded (PostgreSQL refuses a multi-row command
//! that updates one row twice), and so is `RETURNING` (multi-row row order
//! is not promised).
//!
//! A multi-row `INSERT` checks an immediate foreign key at the end of the
//! statement rather than after each row, so a table with a foreign key that
//! references itself always runs once per set (the executor asks the
//! engine's catalog first, [`self_reference_sql`]).
//!
//! A plugin's write batch carries a receipt gate on every statement: the
//! host rewrites its `VALUES (…)` to `SELECT … WHERE NOT EXISTS (… its
//! receipt …)`, with the operation id as each set's last bind.
//! [`ungate_insert`] takes that shape apart again. The gate asks the same
//! question for every set and nothing in the statement can change its
//! answer, so the executor asks it once in the same transaction and then
//! sends the rows as plain chunks, or none when the operation already has a
//! receipt.
//!
//! The shape check reads the adapter's own lowered SQL, never guest text,
//! and anything it does not recognise falls back to one statement per set,
//! so it can only make a write faster, never change it.

use bookclerk_plugin_abi::DbValue;
use sea_orm::DatabaseBackend;

/// Most rows one multi-row `INSERT` chunk carries. Bounds the statement's
/// text and keeps a chunk's prepared form reusable.
pub(crate) const MAX_BULK_ROWS: usize = 500;

/// Most binds one chunk carries on SQLite (its compiled
/// `SQLITE_MAX_VARIABLE_NUMBER` is 32,766).
const SQLITE_MAX_CHUNK_BINDS: usize = 32_000;

/// Most binds one chunk carries on PostgreSQL (the protocol counts binds in
/// a 16-bit field, 65,535).
const POSTGRES_MAX_CHUNK_BINDS: usize = 65_000;

/// A lowered single-row `INSERT` that can be widened to many rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BulkInsert {
    /// Lowered SQL up to and including the `VALUES` keyword.
    prefix: String,
    /// Lowered SQL after the `VALUES` row (empty, or `ON CONFLICT … DO
    /// NOTHING`), without leading whitespace.
    suffix: String,
    /// Placeholders in the one `VALUES` row: binds per set.
    width: usize,
    /// Rows one chunk carries.
    rows_per_chunk: usize,
    /// Which placeholder spelling the chunk uses.
    backend: DatabaseBackend,
    /// The target table's name as the engine's catalog spells it: a quoted
    /// name unquoted, a bare name folded to lower case on PostgreSQL.
    target: String,
}

impl BulkInsert {
    /// Rows one chunk carries, at least 1.
    pub(crate) fn rows_per_chunk(&self) -> usize {
        self.rows_per_chunk
    }

    /// The target table, unquoted. The executor asks the engine whether
    /// it has a foreign key referencing itself before widening (see
    /// [`self_reference_sql`]).
    pub(crate) fn target(&self) -> &str {
        &self.target
    }

    /// The multi-row SQL for a chunk of `rows` sets.
    ///
    /// # Arguments
    ///
    /// * `rows` - Sets in the chunk, at most [`Self::rows_per_chunk`].
    pub(crate) fn chunk_sql(&self, rows: usize) -> String {
        let mut sql = String::with_capacity(self.prefix.len() + rows * (self.width * 5 + 4));
        sql.push_str(&self.prefix);
        sql.push(' ');
        let mut next = 1usize;
        for row in 0..rows {
            if row > 0 {
                sql.push_str(", ");
            }
            sql.push('(');
            for col in 0..self.width {
                if col > 0 {
                    sql.push_str(", ");
                }
                match self.backend {
                    DatabaseBackend::Postgres => {
                        sql.push('$');
                        sql.push_str(&next.to_string());
                    }
                    _ => sql.push('?'),
                }
                next += 1;
            }
            sql.push(')');
        }
        if !self.suffix.is_empty() {
            sql.push(' ');
            sql.push_str(&self.suffix);
        }
        sql
    }
}

/// Recognises a lowered single-row `INSERT` the executor can send as
/// multi-row chunks.
///
/// # Arguments
///
/// * `backend` - The engine the SQL was lowered for.
/// * `lowered` - The statement's lowered SQL, as the engine would run it once.
/// * `width` - Binds per parameter set.
///
/// # Returns
///
/// The bulk shape, or `None` when the statement must run once per set.
pub(crate) fn bulk_insert_shape(
    backend: DatabaseBackend,
    lowered: &str,
    width: usize,
) -> Option<BulkInsert> {
    if width == 0 {
        return None;
    }
    let max_binds = match backend {
        DatabaseBackend::Postgres => POSTGRES_MAX_CHUNK_BINDS,
        DatabaseBackend::Sqlite => SQLITE_MAX_CHUNK_BINDS,
        _ => return None,
    };
    let sql = lowered.trim();
    let tokens = top_level_words(sql)?;
    let first_two: Vec<String> = tokens.iter().take(4).map(|(w, _)| w.clone()).collect();
    let starts = match first_two.as_slice() {
        [a, b, ..] if a == "INSERT" && b == "INTO" => true,
        [a, b, c, d] if a == "INSERT" && b == "OR" && c == "IGNORE" && d == "INTO" => {
            backend == DatabaseBackend::Sqlite
        }
        _ => false,
    };
    if !starts {
        return None;
    }
    let values: Vec<usize> = tokens
        .iter()
        .filter(|(w, _)| w == "VALUES")
        .map(|(_, at)| *at)
        .collect();
    if values.len() != 1 {
        return None;
    }
    if tokens
        .iter()
        .any(|(w, _)| matches!(w.as_str(), "SELECT" | "WITH" | "RETURNING" | "DEFAULT"))
    {
        return None;
    }
    let into_at = tokens
        .iter()
        .find(|(w, _)| w == "INTO")
        .map(|(_, at)| *at)?;
    let (target, quoted) = insert_target(&sql[into_at + "INTO".len()..])?;
    // PostgreSQL folds a bare name to lower case; SQLite compares names
    // without regard to case.
    let target = if quoted || backend != DatabaseBackend::Postgres {
        target
    } else {
        target.to_ascii_lowercase()
    };
    let values_at = values[0];
    let prefix = &sql[..values_at + "VALUES".len()];
    let rest = sql[values_at + "VALUES".len()..].trim_start();
    let (placeholders, after) = values_row(rest, backend)?;
    if placeholders != width {
        return None;
    }
    let suffix = after.trim();
    if !suffix.is_empty() {
        let words = top_level_words(suffix)?;
        let names: Vec<&str> = words.iter().map(|(w, _)| w.as_str()).collect();
        let conflict = names.len() >= 4
            && names[0] == "ON"
            && names[1] == "CONFLICT"
            && names[names.len() - 2] == "DO"
            && names[names.len() - 1] == "NOTHING";
        if !conflict || names.contains(&"UPDATE") {
            return None;
        }
    }
    Some(BulkInsert {
        prefix: prefix.to_string(),
        suffix: suffix.to_string(),
        width,
        rows_per_chunk: (max_binds / width).clamp(1, MAX_BULK_ROWS),
        backend,
        target,
    })
}

/// Query that finds the receipt an insert's gate looks for, with the
/// operation id as its one bind. No row means the gate is open.
pub(crate) fn receipt_gate_sql(backend: DatabaseBackend) -> String {
    receipt_lookup(backend, 1)
}

/// The lookup inside a receipt gate, with the operation id as the statement's
/// `n`th bind (from 1).
fn receipt_lookup(backend: DatabaseBackend, n: usize) -> String {
    let bind = match backend {
        DatabaseBackend::Postgres => format!("${n}"),
        _ => "?".to_string(),
    };
    format!("SELECT 1 FROM bookclerk_receipts WHERE operation_id = {bind}")
}

/// Takes the host's receipt gate off a lowered single-row `INSERT`.
///
/// Recognises the two forms the wrap and the lowering produce for a guest's
/// `INSERT … VALUES (?, …)` and `INSERT OR IGNORE … VALUES (?, …)`:
///
/// - `INSERT INTO t (…) SELECT ?, … WHERE NOT EXISTS (…)`
/// - `INSERT INTO t (…) SELECT * FROM (SELECT ?, … WHERE NOT EXISTS (…)) AS
///   bookclerk_src WHERE true ON CONFLICT DO NOTHING`
///
/// # Arguments
///
/// * `backend` - The engine the SQL was lowered for.
/// * `lowered` - The statement's lowered SQL.
/// * `width` - Binds per parameter set, the gate's own included.
///
/// # Returns
///
/// The plain `INSERT … VALUES (…)` over the first `width - 1` binds, or
/// `None` when the statement has any other shape.
pub(crate) fn ungate_insert(
    backend: DatabaseBackend,
    lowered: &str,
    width: usize,
) -> Option<String> {
    let columns = width.checked_sub(1).filter(|n| *n > 0)?;
    let sql = lowered.trim();
    let words = top_level_words(sql)?;
    let select_at = words
        .iter()
        .find(|(w, _)| w == "SELECT")
        .map(|(_, at)| *at)?;
    let insert = &sql[..select_at];
    let source = &sql[select_at..];
    let gate = format!(" WHERE NOT EXISTS ({})", receipt_lookup(backend, width));
    let (wrapped, source) = match source.strip_prefix("SELECT * FROM (") {
        Some(inner) => (true, inner),
        None => (false, source),
    };
    let (row, tail) = source.strip_prefix("SELECT ")?.split_once(gate.as_str())?;
    let row = format!("({})", row.trim());
    let (count, after) = values_row(&row, backend)?;
    if count != columns || !after.is_empty() {
        return None;
    }
    let suffix = if wrapped {
        let conflict = tail.strip_prefix(") AS bookclerk_src WHERE true")?.trim();
        if conflict != "ON CONFLICT DO NOTHING" {
            return None;
        }
        conflict
    } else if tail.trim().is_empty() {
        ""
    } else {
        return None;
    };
    Some(
        format!("{insert}VALUES {row} {suffix}")
            .trim_end()
            .to_string(),
    )
}

/// The operation id every set's receipt gate asks about: the last bind of
/// each set, when all of them carry the same text.
pub(crate) fn shared_gate_bind(sets: &[Vec<DbValue>]) -> Option<&DbValue> {
    let first = sets.first()?.last()?;
    let same =
        matches!(first, DbValue::Text(_)) && sets.iter().all(|set| set.last() == Some(first));
    same.then_some(first)
}

/// Reads the table name at the start of `s` (after `INTO`): a bare
/// identifier or a double-quoted one with `""` escapes, and whether it was
/// quoted. A schema-qualified or otherwise unrecognised target gives
/// `None`, so the statement runs once per set.
fn insert_target(s: &str) -> Option<(String, bool)> {
    let s = s.trim_start();
    let quoted_name = s.starts_with('"');
    let (name, rest) = if let Some(quoted) = s.strip_prefix('"') {
        let mut name = String::new();
        let mut chars = quoted.char_indices();
        let end = loop {
            let (at, c) = chars.next()?;
            if c == '"' {
                if quoted[at + 1..].starts_with('"') {
                    name.push('"');
                    chars.next();
                    continue;
                }
                break at + 1;
            }
            name.push(c);
        };
        (name, &quoted[end..])
    } else {
        let end = s
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(s.len());
        (s[..end].to_string(), &s[end..])
    };
    let rest = rest.trim_start();
    (!name.is_empty() && !rest.starts_with('.')).then_some((name, quoted_name))
}

/// Engine catalog query that answers whether a table has a foreign key
/// referencing the table itself, with the table name as its one bind.
///
/// A multi-row `INSERT` checks such a key at the end of the statement, so
/// rows that refer to a later row of the same chunk would pass, while one
/// statement per set fails on the first of them. The executor widens only
/// when this query finds no such key, so widening never changes whether a
/// request succeeds.
///
/// # Returns
///
/// The SQL, or `None` for an engine the bulk path does not serve.
pub(crate) fn self_reference_sql(backend: DatabaseBackend) -> Option<&'static str> {
    match backend {
        DatabaseBackend::Sqlite => Some(
            "SELECT 1 FROM pragma_foreign_key_list(?1) WHERE \"table\" = ?1 COLLATE NOCASE LIMIT 1",
        ),
        // `quote_ident` keeps the catalog spelling, which `to_regclass`
        // then resolves; an unknown name gives NULL, never an error that
        // would abort the transaction.
        DatabaseBackend::Postgres => Some(
            "SELECT 1 FROM pg_constraint WHERE contype = 'f' \
             AND conrelid = to_regclass(quote_ident($1)) AND confrelid = conrelid LIMIT 1",
        ),
        _ => None,
    }
}

/// Parses `( p, p, … )` at the start of `s`, where each `p` is a
/// placeholder in order (`?` on SQLite, `$1`, `$2`, … on PostgreSQL).
///
/// # Returns
///
/// The placeholder count and the text after the closing parenthesis.
fn values_row(s: &str, backend: DatabaseBackend) -> Option<(usize, &str)> {
    let mut rest = s.strip_prefix('(')?;
    let mut count = 0usize;
    loop {
        rest = rest.trim_start();
        let expected = count + 1;
        rest = match backend {
            DatabaseBackend::Postgres => {
                let tail = rest.strip_prefix('$')?;
                let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
                if digits == 0 || tail[..digits].parse::<usize>().ok()? != expected {
                    return None;
                }
                &tail[digits..]
            }
            _ => rest.strip_prefix('?')?,
        };
        count = expected;
        rest = rest.trim_start();
        if let Some(after) = rest.strip_prefix(')') {
            return Some((count, after));
        }
        rest = rest.strip_prefix(',')?;
    }
}

/// Upper-cased bare words outside quotes, comments and parentheses, with
/// their byte offsets.
///
/// # Returns
///
/// `None` when the text has a comment, an unbalanced parenthesis or an
/// unclosed quote, which the bulk path does not try to understand.
fn top_level_words(sql: &str) -> Option<Vec<(String, usize)>> {
    let bytes = sql.as_bytes();
    let mut words = Vec::new();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let c = bytes[i];
        match c {
            b'\'' | b'"' | b'`' => {
                let close = bytes[i + 1..].iter().position(|b| *b == c)?;
                i += close + 2;
                continue;
            }
            b'-' if bytes.get(i + 1) == Some(&b'-') => return None,
            b'/' if bytes.get(i + 1) == Some(&b'*') => return None,
            b'(' => depth += 1,
            b')' => depth = depth.checked_sub(1)?,
            _ if c.is_ascii_alphabetic() || c == b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                if depth == 0 {
                    words.push((sql[start..i].to_ascii_uppercase(), start));
                }
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    (depth == 0).then_some(words)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn the_target_table_is_read_unquoted() {
        let target = |sql: &str| {
            bulk_insert_shape(DatabaseBackend::Sqlite, sql, 1).map(|s| s.target().to_string())
        };
        assert_eq!(target("INSERT INTO t (a) VALUES (?)").as_deref(), Some("t"));
        assert_eq!(
            target("INSERT OR IGNORE INTO \"My \"\"T\"\"\" (a) VALUES (?)").as_deref(),
            Some("My \"T\"")
        );
        assert_eq!(target("INSERT INTO main.t (a) VALUES (?)"), None);
        let pg = bulk_insert_shape(
            DatabaseBackend::Postgres,
            "INSERT INTO Books (a) VALUES ($1)",
            1,
        )
        .map(|s| s.target().to_string());
        assert_eq!(pg.as_deref(), Some("books"));
        assert_eq!(target("INSERT INTO \"s\".\"t\" (a) VALUES (?)"), None);
    }

    #[test]
    fn plain_inserts_widen_to_numbered_rows() {
        let shape = bulk_insert_shape(
            DatabaseBackend::Postgres,
            r#"INSERT INTO "t" ("a", "b") VALUES ($1, $2)"#,
            2,
        )
        .expect("bulk");
        assert_eq!(
            shape.chunk_sql(3),
            r#"INSERT INTO "t" ("a", "b") VALUES ($1, $2), ($3, $4), ($5, $6)"#
        );
        let sqlite =
            bulk_insert_shape(DatabaseBackend::Sqlite, "insert into t (a) values (?)", 1).unwrap();
        assert_eq!(sqlite.chunk_sql(2), "insert into t (a) values (?), (?)");
        assert_eq!(sqlite.rows_per_chunk(), MAX_BULK_ROWS);
    }

    #[test]
    fn do_nothing_conflicts_and_or_ignore_widen() {
        let shape = bulk_insert_shape(
            DatabaseBackend::Postgres,
            "INSERT INTO t (a, b) VALUES ($1, $2) ON CONFLICT (a) DO NOTHING",
            2,
        )
        .unwrap();
        assert_eq!(
            shape.chunk_sql(2),
            "INSERT INTO t (a, b) VALUES ($1, $2), ($3, $4) ON CONFLICT (a) DO NOTHING"
        );
        assert!(bulk_insert_shape(
            DatabaseBackend::Sqlite,
            "INSERT OR IGNORE INTO t (a) VALUES (?)",
            1
        )
        .is_some());
        assert!(bulk_insert_shape(
            DatabaseBackend::Postgres,
            "INSERT OR IGNORE INTO t (a) VALUES ($1)",
            1
        )
        .is_none());
    }

    #[test]
    fn anything_else_runs_once_per_set() {
        for (backend, sql, width) in [
            (DatabaseBackend::Sqlite, "UPDATE t SET a = ? WHERE b = ?", 2),
            (DatabaseBackend::Sqlite, "DELETE FROM t WHERE a = ?", 1),
            (
                DatabaseBackend::Sqlite,
                "INSERT INTO t (a) VALUES (? + 1)",
                1,
            ),
            (
                DatabaseBackend::Sqlite,
                "INSERT INTO t (a, b) VALUES (?, 'x')",
                1,
            ),
            (
                DatabaseBackend::Sqlite,
                "INSERT INTO t (a) VALUES (?) RETURNING a",
                1,
            ),
            (DatabaseBackend::Sqlite, "INSERT INTO t (a) SELECT ?", 1),
            (
                DatabaseBackend::Sqlite,
                "INSERT INTO t (a) VALUES (?), (?)",
                2,
            ),
            (
                DatabaseBackend::Sqlite,
                "INSERT INTO t (a) VALUES (?) -- c",
                1,
            ),
            (DatabaseBackend::Sqlite, "INSERT INTO t DEFAULT VALUES", 0),
            (DatabaseBackend::Sqlite, "INSERT INTO t (a) VALUES (?)", 2),
            (
                DatabaseBackend::Postgres,
                "INSERT INTO t (a, b) VALUES ($2, $1)",
                2,
            ),
            (
                DatabaseBackend::Postgres,
                "INSERT INTO t (a) VALUES ($1::bigint)",
                1,
            ),
            (
                DatabaseBackend::Postgres,
                "INSERT INTO t (a) VALUES ($1) ON CONFLICT (a) DO UPDATE SET a = excluded.a",
                1,
            ),
            (
                DatabaseBackend::Postgres,
                "WITH x AS (SELECT 1) INSERT INTO t (a) VALUES ($1)",
                1,
            ),
            (DatabaseBackend::MySql, "INSERT INTO t (a) VALUES (?)", 1),
        ] {
            assert!(bulk_insert_shape(backend, sql, width).is_none(), "{sql}");
        }
    }

    #[test]
    fn quoted_values_words_are_not_keywords() {
        let shape = bulk_insert_shape(
            DatabaseBackend::Sqlite,
            r#"INSERT INTO "values" ("select") VALUES (?)"#,
            1,
        )
        .unwrap();
        assert_eq!(
            shape.chunk_sql(2),
            r#"INSERT INTO "values" ("select") VALUES (?), (?)"#
        );
    }

    #[test]
    fn wide_rows_shrink_the_chunk_under_the_bind_cap() {
        let cols: Vec<String> = (1..=200).map(|i| format!("${i}")).collect();
        let sql = format!("INSERT INTO t VALUES ({})", cols.join(", "));
        let shape = bulk_insert_shape(DatabaseBackend::Postgres, &sql, 200).unwrap();
        assert_eq!(shape.rows_per_chunk(), 325);
    }

    /// The executor's own lowering of typical canonical inserts is what the
    /// bulk path recognises on both engines, so the acceleration does not
    /// silently fall back to one statement per set.
    #[test]
    fn lowered_canonical_inserts_take_the_bulk_path() {
        use bookclerk_plugin_abi::{
            typecheck_execute_request_proofs, DbPlanStatementKind, DbResultSelection, DbValue,
            ExecuteRequest, SqlType, SqlTypeEnv, TypedDbStatement,
        };
        let mut env = SqlTypeEnv::new();
        env.insert_table(
            "chapters",
            vec![
                ("id".into(), SqlType::Integer),
                ("title".into(), SqlType::Text),
                ("uuid".into(), SqlType::Text),
            ],
        );
        for sql in [
            "INSERT INTO chapters (id, title, uuid) VALUES (?, ?, ?)",
            "INSERT INTO chapters (id, title, uuid) VALUES (?, ?, ?) ON CONFLICT (id) DO NOTHING",
        ] {
            let req = ExecuteRequest {
                operation_id: "op".into(),
                request_hash: String::new(),
                statements: vec![TypedDbStatement {
                    sql: sql.into(),
                    parameters: Vec::new(),
                    kind: DbPlanStatementKind::Execute,
                    max_rows: 0,
                    result_selection: DbResultSelection::AffectedRows,
                    parameter_sets: vec![vec![
                        DbValue::Int64(1),
                        DbValue::Text("one".into()),
                        DbValue::Text("u-1".into()),
                    ]],
                }],
                deadline_unix_ms: 0,
            };
            let proofs = typecheck_execute_request_proofs(&req, &env).expect("typechecks");
            for backend in [DatabaseBackend::Sqlite, DatabaseBackend::Postgres] {
                let lowered = crate::lower::lower_canonical_sql_typed_with(
                    backend,
                    sql,
                    Some(&proofs[0]),
                    Some(&env),
                )
                .expect("lowers");
                assert!(
                    bulk_insert_shape(backend, &lowered, 3).is_some(),
                    "{backend:?} lowered {lowered:?} must take the bulk path"
                );
            }
        }
    }

    /// Lowers `sql` as the executor does, against a `chapters` table.
    fn lowered(backend: DatabaseBackend, sql: &str, set: Vec<DbValue>) -> String {
        use bookclerk_plugin_abi::{
            typecheck_execute_request_proofs, DbPlanStatementKind, DbResultSelection,
            ExecuteRequest, SqlType, TypedDbStatement,
        };
        let mut env = bookclerk_plugin_abi::sql_host_bookkeeping_type_env();
        env.insert_table(
            "chapters",
            vec![
                ("id".into(), SqlType::Integer),
                ("title".into(), SqlType::Text),
            ],
        );
        let req = ExecuteRequest {
            operation_id: "op".into(),
            request_hash: String::new(),
            statements: vec![TypedDbStatement {
                sql: sql.into(),
                parameters: Vec::new(),
                kind: DbPlanStatementKind::Execute,
                max_rows: 0,
                result_selection: DbResultSelection::AffectedRows,
                parameter_sets: vec![set],
            }],
            deadline_unix_ms: 0,
        };
        let proofs = typecheck_execute_request_proofs(&req, &env).expect("typechecks");
        crate::lower::lower_canonical_sql_typed_with(backend, sql, Some(&proofs[0]), Some(&env))
            .expect("lowers")
    }

    /// What the receipt wrap and the lowering make of a guest's inserts is
    /// what [`ungate_insert`] takes apart, on both engines.
    #[test]
    fn a_gated_guest_insert_widens_without_its_gate() {
        let gate = crate::guest_receipt::GUEST_RECEIPT_WRITE_GATE;
        let set = vec![
            DbValue::Int64(1),
            DbValue::Text("one".into()),
            DbValue::Text("op".into()),
        ];
        for (verb, suffix) in [
            ("INSERT", ""),
            ("INSERT OR IGNORE", " ON CONFLICT DO NOTHING"),
        ] {
            for (backend, rows) in [
                (DatabaseBackend::Sqlite, "(?, ?), (?, ?)"),
                (DatabaseBackend::Postgres, "($1, $2), ($3, $4)"),
            ] {
                let sql = format!("{verb} INTO chapters (id, title) SELECT ?, ? WHERE {gate}");
                let lowered = lowered(backend, &sql, set.clone());
                let plain = ungate_insert(backend, &lowered, 3).expect("gated insert");
                let shape = bulk_insert_shape(backend, &plain, 2).expect("bulk");
                assert_eq!(shape.target(), "chapters");
                assert_eq!(
                    shape.chunk_sql(2),
                    format!("INSERT INTO chapters (id, title) VALUES {rows}{suffix}")
                );
            }
        }
    }

    #[test]
    fn only_the_hosts_own_gate_is_taken_off() {
        let gate = "NOT EXISTS (SELECT 1 FROM bookclerk_receipts WHERE operation_id = ?)";
        for (sql, width) in [
            // No gate, another predicate, or more than the gate.
            ("INSERT INTO t (a) VALUES (?)".to_string(), 1),
            ("INSERT INTO t (a) SELECT ? WHERE a = ?".to_string(), 2),
            (
                format!("INSERT INTO t (a) SELECT ? WHERE {gate} AND 1 = 1"),
                2,
            ),
            (format!("INSERT INTO t (a) SELECT ? FROM u WHERE {gate}"), 2),
            (format!("INSERT INTO t (a) SELECT ? + 1 WHERE {gate}"), 2),
            (
                format!("INSERT INTO t (a) SELECT ? WHERE {gate} RETURNING a"),
                2,
            ),
            // A bind count that does not match the row.
            (format!("INSERT INTO t (a) SELECT ? WHERE {gate}"), 3),
            (format!("INSERT INTO t (a) SELECT ? WHERE {gate}"), 1),
            (
                format!(
                    "INSERT INTO t (a) SELECT * FROM (SELECT ? WHERE {gate}) AS bookclerk_src \
                     WHERE true ON CONFLICT (a) DO UPDATE SET a = 1"
                ),
                2,
            ),
            (format!("UPDATE t SET a = ? WHERE {gate}"), 2),
        ] {
            assert_eq!(
                ungate_insert(DatabaseBackend::Sqlite, &sql, width),
                None,
                "{sql}"
            );
        }
        // PostgreSQL's numbered gate bind must be the set's last one.
        let sql = "INSERT INTO t (a) SELECT $1 WHERE NOT EXISTS (SELECT 1 FROM \
                   bookclerk_receipts WHERE operation_id = $1)";
        assert_eq!(ungate_insert(DatabaseBackend::Postgres, sql, 2), None);
    }

    #[test]
    fn the_gate_is_shared_only_when_every_set_asks_the_same() {
        let set = |id: &str| vec![DbValue::Int64(1), DbValue::Text(id.into())];
        assert_eq!(
            shared_gate_bind(&[set("op"), set("op")]),
            Some(&DbValue::Text("op".into()))
        );
        assert_eq!(shared_gate_bind(&[set("op"), set("other")]), None);
        assert_eq!(shared_gate_bind(&[vec![DbValue::Int64(1)]]), None);
        assert_eq!(shared_gate_bind(&[]), None);
    }
}
