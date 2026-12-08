//! Shared SeaORM execute helpers used by typed [`crate::typed`] execution.

#![allow(clippy::missing_docs_in_private_items)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use bookclerk_plugin_abi::{DbCapabilities, DbPlanStatementKind, SqlTypeEnv};
use futures::TryStreamExt;
use sea_orm::{ConnectionTrait, DbErr, ExecResult, QueryResult, Statement, StreamTrait, Value};
use serde_json::Value as JsonValue;

use crate::proxy_txn::{
    consume_atomic_interrupt, note_query_row, AtomicInterruptKind, AtomicInterruptPhase,
};

/// Real engine the adapter opened.
///
/// Hosts must not construct this from a SeaORM proxy connection. Physical
/// lowering ([`crate::lower_canonical_sql`]) happens only against this identity.
/// Unknown SeaORM backends fail closed — never default to SQLite.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PhysicalEngine {
    /// SQLite physical engine (rusqlite / files).
    Sqlite,
    /// PostgreSQL 16+ physical engine.
    Postgres,
}

/// Fail closed on SeaORM backends that are not BookclerkSQL engines.
///
/// # Panics
///
/// Always panics: MySQL and unknown SeaORM backends are not BookclerkSQL engines.
#[inline]
pub(crate) fn reject_unknown_seaorm_backend(backend: sea_orm::DatabaseBackend) -> ! {
    panic!("BookclerkSQL adapters do not support SeaORM backend {backend:?}")
}

impl PhysicalEngine {
    /// SQLite physical engine.
    #[must_use]
    pub const fn sqlite() -> Self {
        Self::Sqlite
    }

    /// PostgreSQL physical engine.
    #[must_use]
    pub const fn postgres() -> Self {
        Self::Postgres
    }

    /// Adapter-only: the backend of a connection this adapter opened.
    ///
    /// # Panics
    ///
    /// Panics on SeaORM backends that are not BookclerkSQL engines (including
    /// MySQL and future unknown variants).
    #[must_use]
    pub fn from_adapter_backend(backend: sea_orm::DatabaseBackend) -> Self {
        match backend {
            sea_orm::DatabaseBackend::Postgres => Self::Postgres,
            sea_orm::DatabaseBackend::Sqlite => Self::Sqlite,
            other => reject_unknown_seaorm_backend(other),
        }
    }

    /// SeaORM backend used for physical SQL and typed binds.
    #[must_use]
    pub const fn backend(self) -> sea_orm::DatabaseBackend {
        match self {
            Self::Postgres => sea_orm::DatabaseBackend::Postgres,
            Self::Sqlite => sea_orm::DatabaseBackend::Sqlite,
        }
    }

    /// Timing source label for this physical engine.
    #[must_use]
    pub const fn timing_source(self) -> &'static str {
        match self {
            Self::Postgres => "postgres_txn",
            Self::Sqlite => "sqlite_txn",
        }
    }
}

/// How leftover host SQL reaches a SeaORM connection.
///
/// [`Self::Canonical`] is sqlite-shaped transport with no physical lowering
/// (production plugin-host proxy). [`Self::InProcess`] lowers exactly once
/// using the engine of the opened adapter connection (native sqlite / postgres
/// tests). Host/library code must not name [`PhysicalEngine`].
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SqlExecTarget {
    /// Canonical `?` SQL. Adapters lower after RPC.
    #[default]
    Canonical,
    /// In-process adapter connection. Infer the engine from the connection
    /// and lower once.
    InProcess,
}

impl SqlExecTarget {
    /// True when leftover SQL is physically lowered by the adapter SDK.
    #[must_use]
    pub const fn lowers(self) -> bool {
        matches!(self, Self::InProcess)
    }
}

/// Session-level cancel / deadline for one atomic attempt (not hashed).
#[derive(Clone, Default)]
pub struct AtomicSession {
    /// Host RPC cancel flag, when the guest shares a process with the host.
    pub cancel: Option<Arc<AtomicBool>>,
    /// Guest-visible deadline (`deadlineUnixMs` on the wire).
    pub deadline_unix_ms: Option<u64>,
    /// Extra catalog snapshot merged before typing host-authored SQL
    /// (canonical host schema). Empty for plugin-binding execute.
    pub type_env: SqlTypeEnv,
    /// On PostgreSQL inside an open transaction, set `statement_timeout`
    /// to the time left before [`Self::deadline_unix_ms`] ahead of every
    /// statement, so the server cancels any one of them at the deadline
    /// (a read view's end).
    pub bound_each_statement: bool,
}

impl AtomicSession {
    /// Builds session control from a wire `deadlineUnixMs`.
    #[must_use]
    pub fn from_deadline(deadline_unix_ms: Option<u64>) -> Self {
        Self {
            cancel: None,
            deadline_unix_ms,
            type_env: SqlTypeEnv::new(),
            bound_each_statement: false,
        }
    }

    /// Bounds every PostgreSQL statement of a batch in an open transaction
    /// by the time left before the deadline (see
    /// [`Self::bound_each_statement`]).
    #[must_use]
    pub fn bounding_each_statement(mut self) -> Self {
        self.bound_each_statement = true;
        self
    }

    /// Attaches a host cancel flag (job fence) to this session.
    #[must_use]
    pub fn with_cancel(mut self, cancel: Option<Arc<AtomicBool>>) -> Self {
        self.cancel = cancel;
        self
    }

    /// Merges `env` (typically the canonical host schema) into this session so
    /// host DML is typed against library tables, not the plugin catalog.
    #[must_use]
    pub fn with_type_env(mut self, env: SqlTypeEnv) -> Self {
        self.type_env = env;
        self
    }

    /// Checks cancel / deadline / test inject at `phase`.
    ///
    /// # Errors
    ///
    /// Returns when the session is cancelled, past deadline, or a test inject fires.
    pub(crate) fn check(&self, phase: AtomicInterruptPhase) -> Result<(), DbErr> {
        if let Some(kind) = consume_atomic_interrupt(phase) {
            return Err(interrupt_err(phase, kind));
        }
        let cancelled = self
            .cancel
            .as_ref()
            .is_some_and(|c| c.load(Ordering::SeqCst));
        let expired = self.deadline_unix_ms.is_some_and(|ms| unix_now_ms() >= ms);
        if cancelled {
            return Err(interrupt_err(phase, AtomicInterruptKind::Cancel));
        }
        if expired {
            return Err(interrupt_err(phase, AtomicInterruptKind::Deadline));
        }
        Ok(())
    }
}

/// Per-statement result bounds. Row/byte `0` means unlimited at execute time.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExecCaps {
    /// Maximum rows a statement may return (`0` = unlimited).
    pub max_result_rows: u32,
    /// Maximum JSON bytes of one statement's rows (`0` = unlimited).
    pub max_result_bytes: u32,
    /// Maximum UTF-8 / blob bytes of one cell (`0` = unlimited).
    pub max_cell_bytes: u32,
    /// Maximum encoded bytes of the whole atomic reply (`0` = unlimited).
    pub max_atomic_result_bytes: u32,
}

impl From<u32> for ExecCaps {
    fn from(max_result_rows: u32) -> Self {
        Self {
            max_result_rows,
            max_result_bytes: 0,
            max_cell_bytes: 0,
            max_atomic_result_bytes: 0,
        }
    }
}

impl ExecCaps {
    /// Copies negotiated capability limits into the executor.
    #[must_use]
    pub fn from_capabilities(caps: &DbCapabilities) -> Self {
        Self {
            max_result_rows: caps.max_result_rows,
            max_result_bytes: caps.max_result_bytes,
            max_cell_bytes: caps.max_cell_bytes,
            max_atomic_result_bytes: caps.max_atomic_result_bytes,
        }
    }

    /// The caps an `executeStreamed` batch runs under: the streamed byte and
    /// row budgets in place of the inline result caps.
    ///
    /// # Returns
    ///
    /// `None` when `caps` advertises no streamed budget.
    #[must_use]
    pub fn streamed_from_capabilities(caps: &DbCapabilities) -> Option<Self> {
        caps.streamed().map(|caps| Self::from_capabilities(&caps))
    }
}

/// Maps a session interrupt onto a guest-classifiable [`DbErr`].
fn interrupt_err(phase: AtomicInterruptPhase, kind: AtomicInterruptKind) -> DbErr {
    let around_commit = matches!(phase, AtomicInterruptPhase::AroundCommit);
    let msg = match (around_commit, kind) {
        (true, _) => "database commit failed: session interrupt at commit",
        (false, AtomicInterruptKind::Cancel) => "cancelled: atomic session cancelled",
        (false, AtomicInterruptKind::Deadline) => "deadline_exceeded: atomic deadline elapsed",
    };
    DbErr::Custom(msg.into())
}

/// Current unix time in milliseconds.
fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Remaining milliseconds until `deadline_unix_ms` (`None` if unlimited).
pub(crate) fn remaining_deadline_ms(deadline_unix_ms: Option<u64>) -> Option<u64> {
    let dl = deadline_unix_ms?;
    Some(dl.saturating_sub(unix_now_ms()).max(1))
}

/// Wraps a host-tagged [`bookclerk_plugin_abi::DbPlanStatementKind::Select`] so the engine stops
/// after `cap + 1` rows. Callers must not pass DML `RETURNING` SQL.
#[must_use]
pub fn cap_query_sql(sql: &str, max_result_rows: u32) -> String {
    if max_result_rows == 0 {
        return sql.to_string();
    }
    let n = u64::from(max_result_rows) + 1;
    let inner = sql.trim().trim_end_matches(';');
    format!("SELECT * FROM ({inner}) AS _bc_cap LIMIT {n}")
}

/// Collects at most `max_result_rows + 1` engine rows (no JSON conversion),
/// holding the cells retained so far under `max_result_bytes` (`0` =
/// unlimited).
///
/// PostgreSQL is streamed, and each row's wire bytes count toward the byte
/// budget as it arrives, so a result of wide rows fails on `maxResultBytes`
/// before the adapter retains it whole; the row budget alone (250 000 rows
/// under the streamed caps) would let 256 KiB cells reach tens of GiB. The
/// wire bytes are a lower bound of the encoded result, so a result that
/// passes here is still checked once encoded. SQLite goes through the
/// rusqlite proxy, which stops the cursor at the same caps (and records
/// positional column metadata).
///
/// # Errors
///
/// Returns when the engine stream/query fails or the rows seen so far
/// exceed `max_result_bytes`.
pub(crate) async fn collect_capped_query_results<C>(
    conn: &C,
    stmt: Statement,
    max_result_rows: u32,
    max_result_bytes: u32,
) -> Result<Vec<QueryResult>, DbErr>
where
    C: ConnectionTrait + StreamTrait,
{
    let stop_after = row_stop_after(max_result_rows);
    if ConnectionTrait::get_database_backend(conn) == sea_orm::DatabaseBackend::Postgres {
        let stream = conn.stream_raw(stmt).await?;
        futures::pin_mut!(stream);
        let mut rows = Vec::new();
        let mut payload = 0usize;
        while let Some(row) = stream.try_next().await? {
            let _ = note_query_row();
            note_encoded_result_bytes(&mut payload, pg_row_payload_len(&row), max_result_bytes)?;
            rows.push(row);
            if rows.len() >= stop_after {
                break;
            }
        }
        return Ok(rows);
    }
    let rows = conn.query_all_raw(stmt).await?;
    Ok(rows.into_iter().take(stop_after).collect())
}

/// Encoded bytes every result row costs besides its cells: the row's
/// pointer in the `rows` list and its `values` list tag word.
pub(crate) const ENCODED_ROW_OVERHEAD_BYTES: usize = 16;

/// Encoded bytes every cell costs besides its payload: a `DbValue` is two
/// data words (union discriminant and inline scalar) in a struct list
/// before any text or bytes it points to.
pub(crate) const ENCODED_CELL_OVERHEAD_BYTES: usize = 16;

/// Lower bound of one PostgreSQL row's encoded size (`0` for a non-Postgres
/// row).
///
/// Charges the row and cell framing of the encoded result plus each cell's
/// wire bytes: text and `bytea` cells arrive as their own bytes and numbers
/// as a few. The sum stays below the row's encoded size, so it stops a wide
/// result early without rejecting one the encoded check accepts, and the
/// framing charge keeps a result of many NULL or empty cells, which carry no
/// wire bytes, from growing unbounded under the row budget.
fn pg_row_payload_len(row: &QueryResult) -> usize {
    use sea_orm::sqlx::Row as _;
    let Some(pg) = row.try_as_pg_row() else {
        return 0;
    };
    let cells = pg.len();
    let payload: usize = (0..cells)
        .map(|i| {
            pg.try_get_raw(i)
                .ok()
                .and_then(|cell| cell.as_bytes().ok().map(<[u8]>::len))
                .unwrap_or(0)
        })
        .sum();
    payload
        .saturating_add(ENCODED_ROW_OVERHEAD_BYTES)
        .saturating_add(cells.saturating_mul(ENCODED_CELL_OVERHEAD_BYTES))
}

/// Lower bound of one engine row's encoded size, for paging a streamed
/// read: a PostgreSQL row's cell bytes and framing ([`pg_row_payload_len`]),
/// a SQLite proxy row's ([`proxy_row_payload_len`]), and for any other
/// engine the row framing alone (its pages are bounded by row count
/// instead).
pub(crate) fn row_payload_len(row: &QueryResult) -> usize {
    if row.try_as_pg_row().is_some() {
        pg_row_payload_len(row)
    } else if let Some(proxy) = row.try_as_proxy_row() {
        proxy_row_payload_len(proxy.values.values())
    } else {
        ENCODED_ROW_OVERHEAD_BYTES
    }
}

/// Lower bound of one SQLite proxy row's encoded size, as
/// the PostgreSQL path charges a PostgreSQL row.
///
/// Charges the row and cell framing of the encoded result plus each cell's
/// raw bytes: text as its UTF-8 bytes and a blob as its bytes, numbers and
/// NULL as nothing beyond their framing. The encoded result carries text
/// and blobs unescaped, so counting the JSON form instead (six bytes for a
/// control character, four thirds for a blob in base64) would refuse a
/// result the encoded check accepts. The sum stays below the row's encoded
/// size; the encoded result is still checked once built.
#[must_use]
pub fn proxy_row_payload_len<'a>(values: impl IntoIterator<Item = &'a Value>) -> usize {
    let mut cells = 0usize;
    let mut payload = 0usize;
    for value in values {
        cells = cells.saturating_add(1);
        payload = payload.saturating_add(match value {
            Value::String(Some(s)) => s.len(),
            Value::Char(Some(c)) => c.len_utf8(),
            Value::Bytes(Some(b)) => b.len(),
            _ => 0,
        });
    }
    payload
        .saturating_add(ENCODED_ROW_OVERHEAD_BYTES)
        .saturating_add(cells.saturating_mul(ENCODED_CELL_OVERHEAD_BYTES))
}

/// Uniform `rowsAffected` by host-authored kind.
pub(crate) fn rows_affected_for_kind(kind: DbPlanStatementKind, returned_rows: usize) -> u64 {
    match kind {
        DbPlanStatementKind::Select => 0,
        DbPlanStatementKind::Returning => u64::try_from(returned_rows).unwrap_or(u64::MAX),
        DbPlanStatementKind::Execute => 0,
    }
}

/// Fetch one extra row past a positive cap so overflow can fail closed.
fn row_stop_after(max_result_rows: u32) -> usize {
    if max_result_rows == 0 {
        usize::MAX
    } else {
        usize::try_from(max_result_rows)
            .unwrap_or(usize::MAX)
            .saturating_add(1)
    }
}

/// UTF-8 / JSON length of one cell used for `maxCellBytes`.
pub fn json_cell_utf8_len(v: &JsonValue) -> usize {
    match v {
        JsonValue::String(s) => s.len(),
        JsonValue::Array(_) | JsonValue::Object(_) => v.to_string().len(),
        _ => 0,
    }
}

/// Adds `extra` encoded JSON bytes toward `max_result_bytes`.
///
/// # Errors
///
/// Returns [`DbErr::Custom`] when the running total would exceed the cap.
pub fn note_encoded_result_bytes(
    used: &mut usize,
    extra: usize,
    max_result_bytes: u32,
) -> Result<(), DbErr> {
    if max_result_bytes == 0 {
        return Ok(());
    }
    *used = used.saturating_add(extra);
    let cap = usize::try_from(max_result_bytes).unwrap_or(usize::MAX);
    if *used > cap {
        let used = u64::try_from(*used).unwrap_or(u64::MAX);
        return Err(DbErr::Custom(
            bookclerk_plugin_abi::LimitExceeded::new(
                "maxResultBytes",
                u64::from(max_result_bytes),
                used,
            )
            .to_message(),
        ));
    }
    Ok(())
}

/// Fails closed when `n` exceeds a positive `max_result_rows` cap.
pub(crate) fn exceeds_result_row_cap(n: usize, max_result_rows: u32) -> bool {
    if max_result_rows == 0 {
        return false;
    }
    let cap = usize::try_from(max_result_rows).unwrap_or(usize::MAX);
    n > cap
}

/// Maps a SeaORM cell onto JSON for plan interpretation.
#[must_use]
pub fn sea_value_to_json(v: &Value) -> JsonValue {
    match v {
        Value::Bool(Some(b)) => JsonValue::Bool(*b),
        Value::TinyInt(Some(n)) => JsonValue::from(*n),
        Value::SmallInt(Some(n)) => JsonValue::from(*n),
        Value::Int(Some(n)) => JsonValue::from(*n),
        Value::BigInt(Some(n)) => JsonValue::from(*n),
        Value::TinyUnsigned(Some(n)) => JsonValue::from(*n),
        Value::SmallUnsigned(Some(n)) => JsonValue::from(*n),
        Value::Unsigned(Some(n)) => JsonValue::from(*n),
        Value::BigUnsigned(Some(n)) => JsonValue::from(*n),
        Value::Float(Some(n)) => JsonValue::from(f64::from(*n)),
        Value::Double(Some(n)) => JsonValue::from(*n),
        Value::String(Some(s)) => JsonValue::String(s.clone()),
        Value::Char(Some(c)) => JsonValue::String(c.to_string()),
        Value::Bytes(Some(b)) => JsonValue::String(crate::bytes_to_b64_string(b)),
        _ => JsonValue::Null,
    }
}

/// Encoded JSON length of a SeaORM proxy row (keys, numbers, punctuation).
///
/// The length of the compact JSON object [`sea_value_to_json`] would build
/// from the row, worked out without building it: every result row is
/// measured against `maxResultBytes`, and cloning each cell into a map and
/// printing it cost more than reading the row. Names must be distinct, as
/// a row's column names are.
#[must_use]
pub fn encoded_proxy_row_len<'a>(
    values: impl IntoIterator<Item = (&'a String, &'a Value)>,
) -> usize {
    let mut len = 2usize; // `{` and `}`
    let mut first = true;
    for (name, value) in values {
        if !first {
            len = len.saturating_add(1); // `,`
        }
        first = false;
        len = len
            .saturating_add(json_string_len(name))
            .saturating_add(1) // `:`
            .saturating_add(sea_value_json_len(value));
    }
    len
}

/// Compact JSON length of the cell [`sea_value_to_json`] maps `v` onto.
#[must_use]
pub fn sea_value_json_len(v: &Value) -> usize {
    /// Characters of a printed integer, sign included.
    fn int_len(n: i128) -> usize {
        let digits = n.unsigned_abs().checked_ilog10().map_or(1, |d| {
            usize::try_from(d).map_or(usize::MAX, |d| d.saturating_add(1))
        });
        digits.saturating_add(usize::from(n < 0))
    }
    match v {
        Value::Bool(Some(b)) => {
            if *b {
                4
            } else {
                5
            }
        }
        Value::TinyInt(Some(n)) => int_len(i128::from(*n)),
        Value::SmallInt(Some(n)) => int_len(i128::from(*n)),
        Value::Int(Some(n)) => int_len(i128::from(*n)),
        Value::BigInt(Some(n)) => int_len(i128::from(*n)),
        Value::TinyUnsigned(Some(n)) => int_len(i128::from(*n)),
        Value::SmallUnsigned(Some(n)) => int_len(i128::from(*n)),
        Value::Unsigned(Some(n)) => int_len(i128::from(*n)),
        Value::BigUnsigned(Some(n)) => int_len(i128::from(*n)),
        // Floats are rare in rows; print them the way serde_json does.
        Value::Float(Some(_)) | Value::Double(Some(_)) => sea_value_to_json(v).to_string().len(),
        Value::String(Some(s)) => json_string_len(s),
        Value::Char(Some(c)) => json_string_len(c.encode_utf8(&mut [0; 4])),
        Value::Bytes(Some(b)) => json_string_len(&crate::bytes_to_b64_string(b)),
        _ => 4, // `null`
    }
}

/// UTF-8 length of the cell [`sea_value_to_json`] maps `v` onto, as
/// [`json_cell_utf8_len`] measures it, without building the cell.
#[must_use]
pub fn sea_cell_utf8_len(v: &Value) -> usize {
    match v {
        Value::String(Some(s)) => s.len(),
        Value::Char(Some(c)) => c.len_utf8(),
        Value::Bytes(Some(b)) => crate::bytes_to_b64_string(b).len(),
        _ => 0,
    }
}

/// Length of `s` as a compact JSON string: the quotes, plus each byte,
/// plus serde_json's escapes (`\"`, `\\` and the short control escapes
/// add one byte; any other control character becomes six-byte `\u00XX`).
fn json_string_len(s: &str) -> usize {
    s.bytes().fold(2usize, |len, byte| {
        len.saturating_add(match byte {
            b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 0x08 | 0x0c => 2,
            0x00..=0x1f => 6,
            _ => 1,
        })
    })
}

/// Executes canonical SQL on a physical engine the adapter opened.
///
/// Does **not** run host semantic desugars. Callers must pass already-canonical
/// SQL (`?` placeholders). Host/library code must not call this helper.
///
/// # Errors
///
/// Returns when the engine rejects the lowered statement.
pub async fn execute_physical_sql<C>(
    engine: PhysicalEngine,
    db: &C,
    sql: &str,
    values: impl IntoIterator<Item = Value>,
) -> Result<ExecResult, DbErr>
where
    C: ConnectionTrait,
{
    let backend = engine.backend();
    let lowered = crate::lower_canonical_sql(backend, sql);
    db.execute_raw(Statement::from_sql_and_values(backend, lowered, values))
        .await
}

/// Queries canonical SQL on a physical engine the adapter opened.
///
/// # Errors
///
/// Returns when the engine rejects the lowered statement.
pub async fn query_physical_sql<C>(
    engine: PhysicalEngine,
    db: &C,
    sql: &str,
    values: impl IntoIterator<Item = Value>,
) -> Result<Vec<QueryResult>, DbErr>
where
    C: ConnectionTrait,
{
    query_physical_sql_typed(engine, db, sql, None, values).await
}

/// [`query_physical_sql`] with an optional hash-bound proof (TEXT collate /
/// INTEGER overflow on Postgres).
///
/// # Errors
///
/// Returns when the proof is not bound to `sql` or the engine rejects the work.
pub async fn query_physical_sql_typed<C>(
    engine: PhysicalEngine,
    db: &C,
    sql: &str,
    proof: Option<&bookclerk_plugin_abi::ResolvedStatement>,
    values: impl IntoIterator<Item = Value>,
) -> Result<Vec<QueryResult>, DbErr>
where
    C: ConnectionTrait,
{
    let backend = engine.backend();
    let lowered = crate::lower_canonical_sql_typed(backend, sql, proof)
        .map_err(|err| DbErr::Custom(err.to_string()))?;
    db.query_all_raw(Statement::from_sql_and_values(backend, lowered, values))
        .await
}

#[cfg(test)]
mod tests {
    use super::{
        cap_query_sql, note_encoded_result_bytes, ENCODED_CELL_OVERHEAD_BYTES,
        ENCODED_ROW_OVERHEAD_BYTES,
    };
    use bookclerk_plugin_abi::{
        encoded_statement_result_bytes, DbColumn, DbPlanStatementKind, DbRow, DbType, DbValue,
        LimitExceeded, StatementResult,
    };
    use sea_orm::Value;

    /// Encoded size of a result of `rows` rows of `cells` cells each.
    fn encoded_rows_len(rows: usize, cells: usize, cell: &DbValue) -> usize {
        let columns = (0..cells)
            .map(|i| DbColumn {
                name: format!("c{i}"),
                db_type: DbType::Unspecified,
            })
            .collect();
        let rows = (0..rows)
            .map(|_| DbRow {
                values: vec![cell.clone(); cells],
            })
            .collect();
        let result = StatementResult::from_rows(columns, rows).expect("uniform rows");
        encoded_statement_result_bytes(&result)
            .expect("encodes")
            .len()
    }

    #[test]
    fn row_and_cell_overheads_stay_below_the_encoded_result() {
        for cells in [1usize, 16, 1_600] {
            for cell in [
                DbValue::Null(DbType::Text),
                DbValue::Text(String::new()),
                DbValue::Int64(1),
                DbValue::Text("é".repeat(37)),
            ] {
                let payload = match &cell {
                    DbValue::Text(s) => s.len(),
                    DbValue::Int64(_) => 8,
                    _ => 0,
                };
                let one_more_row =
                    encoded_rows_len(3, cells, &cell) - encoded_rows_len(2, cells, &cell);
                let charged =
                    ENCODED_ROW_OVERHEAD_BYTES + cells * (ENCODED_CELL_OVERHEAD_BYTES + payload);
                assert!(
                    charged <= one_more_row,
                    "{cells} cells of {cell:?}: charged {charged} must not exceed the {one_more_row} encoded bytes a row adds"
                );
                assert!(
                    one_more_row < 2 * charged,
                    "{cells} cells of {cell:?}: the lower bound stays within a factor of two of the {one_more_row} encoded bytes"
                );
            }
        }
    }

    #[test]
    fn a_proxy_row_is_charged_its_raw_bytes_not_their_json_escapes() {
        use super::proxy_row_payload_len;
        // 64 control characters: 384 bytes as JSON, 64 on the wire.
        let control = "\u{1}".repeat(64);
        let row = [
            Value::String(Some(control.clone())),
            Value::Bytes(Some(vec![0xff; 30])),
            Value::BigInt(Some(7)),
            Value::String(None),
        ];
        let charged = proxy_row_payload_len(row.iter());
        assert_eq!(
            charged,
            ENCODED_ROW_OVERHEAD_BYTES + 4 * ENCODED_CELL_OVERHEAD_BYTES + 64 + 30
        );
        let text = DbValue::Text(control.clone());
        let one_more_row = encoded_rows_len(2, 1, &text) - encoded_rows_len(1, 1, &text);
        let one_cell = proxy_row_payload_len([Value::String(Some(control))].iter());
        assert!(
            one_cell <= one_more_row,
            "charged {one_cell} must not exceed the {one_more_row} encoded bytes the row adds"
        );
    }

    #[test]
    fn a_streamed_proxy_row_pages_by_its_cell_bytes() {
        use std::collections::BTreeMap;

        let wide = "w".repeat(192 * 1024);
        let row = sea_orm::QueryResult::from(sea_orm::ProxyRow::new(BTreeMap::from([(
            "body".to_owned(),
            Value::String(Some(wide.clone())),
        )])));
        assert_eq!(
            super::row_payload_len(&row),
            super::proxy_row_payload_len([Value::String(Some(wide))].iter()),
            "a SQLite proxy row is charged its cells, so wide rows close a page early"
        );
    }

    #[test]
    fn result_byte_cap_failure_is_a_typed_limit_message() {
        let mut used = 0usize;
        note_encoded_result_bytes(&mut used, 100, 150).expect("under cap");
        let err = note_encoded_result_bytes(&mut used, 100, 150).expect_err("over cap");
        assert_eq!(
            LimitExceeded::from_message(&err.to_string()),
            Some(LimitExceeded::new("maxResultBytes", 150, 200)),
            "{err}"
        );
        let mut unlimited = 0usize;
        note_encoded_result_bytes(&mut unlimited, 1 << 20, 0).expect("0 is unlimited");
    }

    #[test]
    fn cap_query_sql_wraps_readonly_select() {
        let sql = cap_query_sql("SELECT x FROM t", 5);
        assert!(sql.contains("LIMIT 6"), "{sql}");
        assert!(sql.contains("AS _bc_cap"), "{sql}");
    }

    #[test]
    fn only_select_kind_requests_limit_wrap() {
        assert!(DbPlanStatementKind::Select.wrap_select_limit());
        assert!(!DbPlanStatementKind::Returning.wrap_select_limit());
        assert!(!DbPlanStatementKind::Execute.wrap_select_limit());
    }

    #[test]
    fn encoded_proxy_row_counts_keys_and_numbers() {
        use super::{encoded_proxy_row_len, sea_value_to_json};
        let alias = format!("c00_{}", "x".repeat(40));
        let values = [(alias.clone(), Value::BigInt(Some(1)))];
        let nbytes = encoded_proxy_row_len(values.iter().map(|(k, v)| (k, v)));
        let mut map = serde_json::Map::new();
        map.insert(alias.clone(), sea_value_to_json(&values[0].1));
        assert_eq!(nbytes, serde_json::Value::Object(map).to_string().len());
        assert!(
            nbytes > alias.len(),
            "JSON punctuation and the numeric cell must count: {nbytes} vs alias {}",
            alias.len()
        );
    }

    #[test]
    fn row_and_cell_lengths_match_the_json_they_measure() {
        use super::{
            encoded_proxy_row_len, json_cell_utf8_len, sea_cell_utf8_len, sea_value_json_len,
            sea_value_to_json,
        };
        let mut cells = vec![
            Value::Bool(Some(true)),
            Value::Bool(Some(false)),
            Value::Bool(None),
            Value::String(None),
            Value::TinyInt(Some(i8::MIN)),
            Value::SmallInt(Some(-1)),
            Value::Int(Some(0)),
            Value::Int(Some(9)),
            Value::Int(Some(10)),
            Value::BigInt(Some(i64::MIN)),
            Value::BigInt(Some(i64::MAX)),
            Value::TinyUnsigned(Some(u8::MAX)),
            Value::SmallUnsigned(Some(999)),
            Value::Unsigned(Some(1000)),
            Value::BigUnsigned(Some(u64::MAX)),
            Value::Float(Some(1.5)),
            Value::Float(Some(f32::NAN)),
            Value::Double(Some(-0.0)),
            Value::Double(Some(1e300)),
            Value::Double(Some(f64::INFINITY)),
            Value::Char(Some('"')),
            Value::Char(Some('\u{1}')),
            Value::Char(Some('🦀')),
            Value::Bytes(Some(vec![])),
            Value::Bytes(Some(vec![0, 255, 7, 1])),
            Value::String(Some(String::new())),
            Value::String(Some("plain é 汉 🦀".into())),
            Value::String(Some("q\"b\\n\nr\rt\tb\u{8}f\u{c}".into())),
            Value::String(Some("\u{0}\u{1}\u{1f}\u{7f}\u{80}".into())),
        ];
        // Every byte value, so every escape rule is checked.
        cells.push(Value::String(Some(
            (0u8..=127).map(char::from).collect::<String>(),
        )));
        for cell in &cells {
            let json = sea_value_to_json(cell);
            assert_eq!(sea_value_json_len(cell), json.to_string().len(), "{cell:?}");
            assert_eq!(
                sea_cell_utf8_len(cell),
                json_cell_utf8_len(&json),
                "{cell:?}"
            );
        }
        let names: Vec<String> = (0..cells.len()).map(|i| format!("c{i}\"\u{2}")).collect();
        let row: Vec<(&String, &Value)> = names.iter().zip(&cells).collect();
        let mut map = serde_json::Map::new();
        for (name, value) in &row {
            map.insert((*name).clone(), sea_value_to_json(value));
        }
        assert_eq!(
            encoded_proxy_row_len(row.iter().copied()),
            serde_json::Value::Object(map).to_string().len()
        );
        assert_eq!(encoded_proxy_row_len(std::iter::empty()), 2);
    }

    #[test]
    fn sql_exec_target_separates_canonical_proxy_from_in_process() {
        use super::{PhysicalEngine, SqlExecTarget};
        assert!(!SqlExecTarget::Canonical.lowers());
        assert!(SqlExecTarget::InProcess.lowers());
        assert_eq!(PhysicalEngine::postgres().timing_source(), "postgres_txn");
        assert_eq!(PhysicalEngine::sqlite().timing_source(), "sqlite_txn");
        assert_eq!(
            PhysicalEngine::sqlite().backend(),
            sea_orm::DatabaseBackend::Sqlite
        );
    }

    #[test]
    fn canonical_sql_keeps_question_marks_until_postgres_lower() {
        use sea_orm::DatabaseBackend;
        let sql = "SELECT id FROM t WHERE a = ? AND b IN (?, ?)";
        assert_eq!(
            crate::lower_canonical_sql(DatabaseBackend::Postgres, sql),
            "SELECT id FROM t WHERE a = $1 AND b IN ($2, $3)"
        );
        assert_eq!(
            crate::lower_canonical_sql(DatabaseBackend::Sqlite, sql),
            sql
        );
    }
}
