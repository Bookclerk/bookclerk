//! Native [`ExecuteRequest`] execution.
//!
//! [`DbValue::Text`] stays a string even when the payload starts with `b64:`.
//! [`DbValue::Bytes`] maps to SeaORM bytes. Typed nulls use the matching
//! SeaORM `Value::…(None)` variant so column types survive the round trip.

#![allow(clippy::missing_docs_in_private_items)]

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use futures::TryStreamExt;

use bookclerk_plugin_abi::{
    apply_schema_action_to_env, apply_schema_sql_to_env, assert_proof_matches_sql,
    catalog_companions_for_action, encoded_execute_reply_bytes, encoded_statement_result_bytes,
    parse_create_table_schema, require_portable_text, require_portable_text_binds,
    sql_catalog_create_table_sql, sql_ddl_create_table_sql, sql_host_bookkeeping_type_env,
    sql_schema_create_table_sql, typecheck_execute_request_proofs, AdapterExecuteRequest,
    LimitExceeded, ResolvedStatement, SchemaAction,
};
use bookclerk_plugin_abi::{
    sql_catalog_page_rows, DbColumn, DbPlanStatementKind, DbResultSelection, DbRow, DbTiming,
    DbType, DbValue, ExecuteReply, ExecuteRequest, SqlType, SqlTypeEnv, StatementResult,
    TypedDbStatement, FIRST_PARTY_MAX_RESULT_ROWS, SQL_CATALOG_TABLE, SQL_SCHEMA_TABLE,
};
use bookclerk_plugin_abi::{DbCommitNotice, GuestReceiptPersist};
use sea_orm::{AccessMode, IsolationLevel};
use sea_orm::{
    ConnectionTrait, DatabaseConnection, DatabaseTransaction, DbErr, QueryResult, Statement,
    StreamTrait, TransactionTrait, Value as SeaValue,
};

use crate::exec::{
    collect_capped_query_results, exceeds_result_row_cap, remaining_deadline_ms,
    rows_affected_for_kind, AtomicSession, ExecCaps, PhysicalEngine,
};
use crate::proxy_txn::{
    consume_commit_injection, consume_savepoint_release_injection,
    consume_savepoint_rollback_injection, is_txn_broken, note_commit_failed,
    suspend_execute_row_cap, take_txn_fault, with_exec_budget, AtomicInterruptPhase, ExecBudget,
};
use crate::{
    cap_query_sql, record_query_rows_seen, set_positional_result_columns,
    take_positional_result_columns,
};
use crate::{lower_canonical_sql, lower_canonical_sql_typed};

/// Proven row bound for one statement: `maxRows` when set, otherwise the
/// negotiated adapter cap. Zero on either side means "unlimited".
fn effective_row_cap(stmt_max: u32, caps_max: u32) -> u32 {
    match (stmt_max, caps_max) {
        (0, c) => c,
        (s, 0) => s,
        (s, c) => s.min(c),
    }
}

/// Runs adapter-private catalog + identity companions after a binding DDL statement.
///
/// Companions are generated from **canonical** SQL and executed internally
/// (not extra Cap'n statements).
///
/// # Errors
///
/// Returns [`DbErr`] when a companion statement fails to execute.
async fn apply_binding_companions(
    txn: &impl ConnectionTrait,
    backend: sea_orm::DatabaseBackend,
    canonical: &str,
    action: &SchemaAction,
    apply_catalog: bool,
) -> Result<(), DbErr> {
    let action = idempotent_create_action(txn, canonical, action).await?;
    let mut companions = if apply_catalog {
        catalog_companions_for_action(canonical, Some(&action))
    } else {
        Vec::new()
    };
    if backend == sea_orm::DatabaseBackend::Postgres {
        // Host/restore DDL is stamped `SchemaAction::None` (`bound_empty`).
        // Identity companions still parse canonical AUTOINCREMENT CREATE/DROP.
        let identity = match &action {
            // A fingerprint match skips catalog inserts. Identity companions
            // stay: they are `IF NOT EXISTS` / `OR REPLACE`, and a restore
            // may have dropped `bookclerk_identity` while the catalog row
            // still matches.
            SchemaAction::Create { noop: true, .. } | SchemaAction::None => {
                crate::schema_postgres::postgres_identity_companions(canonical)
            }
            other => crate::schema_postgres::postgres_identity_companions_for_action(
                canonical,
                Some(other),
            ),
        };
        companions.extend(identity);
    }
    for companion in companions {
        txn.execute_raw(Statement::from_string(backend, companion))
            .await?;
    }
    Ok(())
}

/// Reconstructs [`SqlTypeEnv`] from the durable binding catalog, if present.
///
/// A missing catalog table yields an empty environment. RPC/adapter/shape/type
/// errors fail closed. On PostgreSQL the probe runs under a savepoint so a
/// missing-table `SELECT` cannot abort the current transaction (`25P02`).
///
/// # Errors
///
/// Returns [`DbErr`] when the catalog query fails for a reason other than a
/// missing table, or when a catalog cell is malformed.
pub async fn load_sql_type_env(conn: &impl ConnectionTrait) -> Result<SqlTypeEnv, DbErr> {
    load_sql_type_env_capped(conn, FIRST_PARTY_MAX_RESULT_ROWS).await
}

/// [`load_sql_type_env`] paging at `min(max_result_rows, FIRST_PARTY_MAX_RESULT_ROWS)`.
///
/// # Errors
///
/// Returns [`DbErr`] when the catalog query fails for a reason other than a
/// missing table, or when a catalog cell is malformed.
pub async fn load_sql_type_env_capped(
    conn: &impl ConnectionTrait,
    max_result_rows: u32,
) -> Result<SqlTypeEnv, DbErr> {
    let _guard = suspend_execute_row_cap();
    let backend = conn.get_database_backend();
    let savepoint = backend == sea_orm::DatabaseBackend::Postgres
        && conn
            .execute_raw(Statement::from_string(
                backend,
                "SAVEPOINT bookclerk_sql_catalog_load",
            ))
            .await
            .is_ok();
    let loaded =
        load_sql_type_env_paged(conn, backend, sql_catalog_page_rows(max_result_rows)).await;
    match loaded {
        Ok(env) => {
            if savepoint {
                let _ = conn
                    .execute_raw(Statement::from_string(
                        backend,
                        "RELEASE SAVEPOINT bookclerk_sql_catalog_load",
                    ))
                    .await;
            }
            Ok(env)
        }
        Err(err) => {
            if savepoint {
                let _ = conn
                    .execute_raw(Statement::from_string(
                        backend,
                        "ROLLBACK TO SAVEPOINT bookclerk_sql_catalog_load",
                    ))
                    .await;
                let _ = conn
                    .execute_raw(Statement::from_string(
                        backend,
                        "RELEASE SAVEPOINT bookclerk_sql_catalog_load",
                    ))
                    .await;
            }
            if catalog_missing_table(&err) {
                return Ok(SqlTypeEnv::new());
            }
            Err(err)
        }
    }
}

/// Repeat `CREATE TABLE IF NOT EXISTS` against the live catalog.
///
/// A matching fingerprint is a no-op (no second catalog insert). A different
/// fingerprint, or a physical table whose columns are not the canonical ones,
/// fails closed. The check uses the catalog and physical schemas, not an
/// engine error string.
///
/// # Errors
///
/// Returns [`DbErr`] when the physical columns or catalog fingerprint do not
/// match this `CREATE`, or when either snapshot cannot be read.
async fn idempotent_create_action(
    txn: &impl ConnectionTrait,
    canonical: &str,
    action: &SchemaAction,
) -> Result<SchemaAction, DbErr> {
    if matches!(action, SchemaAction::Create { noop: true, .. }) {
        return Ok(action.clone());
    }
    let Some(schema) = parse_create_table_schema(canonical) else {
        return Ok(action.clone());
    };
    if matches!(
        schema.table.as_str(),
        SQL_CATALOG_TABLE
            | SQL_SCHEMA_TABLE
            | bookclerk_plugin_abi::SQL_DDL_TABLE
            | bookclerk_plugin_abi::SQL_IDENTITY_TABLE
    ) {
        return Ok(action.clone());
    }
    let physical = load_physical_table_env(txn, &schema.table).await?;
    if let Some(columns) = physical.table_columns(&schema.table) {
        if !physical_columns_match(&schema.columns, columns) {
            return Err(DbErr::Custom(format!(
                "CREATE TABLE IF NOT EXISTS {} does not match the physical table",
                schema.table
            )));
        }
    }
    let catalog = load_sql_type_env(txn).await?;
    if let Some(existing) = catalog.fingerprint(&schema.table) {
        if !create_fingerprint_matches(txn.get_database_backend(), canonical, &schema, existing) {
            return Err(DbErr::Custom(format!(
                "CREATE TABLE IF NOT EXISTS {} does not match the catalog schema",
                schema.table
            )));
        }
        return Ok(SchemaAction::Create {
            schema: Box::new(schema),
            fingerprint: existing.to_string(),
            noop: true,
        });
    }
    Ok(action.clone())
}

/// True when `existing` is this CREATE, including the Postgres-lowered spelling.
///
/// Host schema apply fingerprints the lowered statement. A later canonical
/// `CREATE TABLE IF NOT EXISTS` is the same definition.
fn create_fingerprint_matches(
    backend: sea_orm::DatabaseBackend,
    canonical: &str,
    schema: &bookclerk_plugin_abi::CreateTableSchema,
    existing: &str,
) -> bool {
    if existing == schema.fingerprint() {
        return true;
    }
    for lowered in [
        crate::schema_postgres::schema_sql_for_backend(backend, canonical),
        crate::schema_postgres::lower_binding_sql_for_backend(backend, canonical),
    ]
    .into_iter()
    .flatten()
    {
        if lowered.as_ref() == canonical {
            continue;
        }
        let Some(parsed) = parse_create_table_schema(lowered.as_ref()) else {
            continue;
        };
        if existing == parsed.fingerprint() {
            return true;
        }
    }
    false
}

fn catalog_missing_table(err: &DbErr) -> bool {
    bookclerk_plugin_abi::reserved_catalog_relation_missing(&err.to_string(), SQL_CATALOG_TABLE)
}

fn schema_missing_table(err: &DbErr) -> bool {
    bookclerk_plugin_abi::reserved_catalog_relation_missing(&err.to_string(), SQL_SCHEMA_TABLE)
}

/// # Errors
///
/// Returns [`DbErr`] when a catalog page query fails or a cell is malformed.
async fn load_sql_type_env_paged(
    conn: &impl ConnectionTrait,
    backend: sea_orm::DatabaseBackend,
    page: u32,
) -> Result<SqlTypeEnv, DbErr> {
    let mut env = SqlTypeEnv::new();
    let mut cursor_table = String::new();
    let mut cursor_ord: i64 = -1;
    loop {
        let sql = lower_canonical_sql(
            backend,
            &format!(
                "SELECT table_name, column_name, sql_type, ordinal, is_identity, default_sql \
                 FROM {SQL_CATALOG_TABLE} \
                 WHERE table_name > ? OR (table_name = ? AND ordinal > ?) \
                 ORDER BY table_name, ordinal LIMIT {page}"
            ),
        );
        let rows = conn
            .query_all_raw(Statement::from_sql_and_values(
                backend,
                sql,
                [
                    SeaValue::String(Some(cursor_table.clone())),
                    SeaValue::String(Some(cursor_table.clone())),
                    SeaValue::BigInt(Some(cursor_ord)),
                ],
            ))
            .await?;
        if rows.is_empty() {
            break;
        }
        let n = rows.len();
        for row in rows {
            let table = query_result_text(&row, "table_name");
            let column = query_result_text(&row, "column_name");
            let ty = query_result_text(&row, "sql_type");
            if table.is_empty() || column.is_empty() {
                return Err(DbErr::Custom(
                    "bookclerk_sql_catalog row is missing table_name or column_name".into(),
                ));
            }
            let Some(sql_ty) = SqlType::from_column_ident(ty.to_ascii_lowercase().as_str()) else {
                return Err(DbErr::Custom(format!(
                    "bookclerk_sql_catalog has unknown sql_type {ty}"
                )));
            };
            let ordinal = query_result_i64(&row, "ordinal").ok_or_else(|| {
                DbErr::Custom("bookclerk_sql_catalog row is missing ordinal".into())
            })?;
            env.insert_column(&table, &column, sql_ty);
            cursor_table = table;
            cursor_ord = ordinal;
            let _ = column;
        }
        if n < usize::try_from(page).unwrap_or(usize::MAX) {
            break;
        }
    }
    let mut schema_cursor = String::new();
    loop {
        let schema_sql = lower_canonical_sql(
            backend,
            &format!(
                "SELECT table_name, fingerprint, identity_column FROM {SQL_SCHEMA_TABLE} \
                 WHERE table_name > ? ORDER BY table_name LIMIT {page}"
            ),
        );
        match conn
            .query_all_raw(Statement::from_sql_and_values(
                backend,
                schema_sql,
                [SeaValue::String(Some(schema_cursor.clone()))],
            ))
            .await
        {
            Ok(rows) => {
                if rows.is_empty() {
                    break;
                }
                let n = rows.len();
                for row in rows {
                    let table = query_result_text(&row, "table_name");
                    let fingerprint = query_result_text(&row, "fingerprint");
                    let identity = query_result_text(&row, "identity_column");
                    if table.is_empty() || fingerprint.is_empty() {
                        return Err(DbErr::Custom(
                            "bookclerk_sql_schema row is missing table_name or fingerprint".into(),
                        ));
                    }
                    let cols = env.table_columns(&table).unwrap_or(&[]).to_vec();
                    env.insert_table_schema(
                        table.clone(),
                        cols,
                        if identity.is_empty() {
                            None
                        } else {
                            Some(identity)
                        },
                        fingerprint,
                    );
                    schema_cursor = table;
                }
                if n < usize::try_from(page).unwrap_or(usize::MAX) {
                    break;
                }
            }
            Err(err) if schema_missing_table(&err) => break,
            Err(err) => return Err(err),
        }
    }
    Ok(env)
}

/// Live physical tables on this connection (host execute only).
///
/// Plugin bindings type against [`SQL_CATALOG_TABLE`], not sqlite_master.
/// Host plans may query tables created outside the canonical host snapshot
/// (tests, `PRAGMA`/raw DDL); those columns are merged here so typing still
/// runs.
///
/// # Errors
///
/// Returns [`DbErr`] when the physical catalog query fails.
pub async fn load_physical_sql_type_env(conn: &impl ConnectionTrait) -> Result<SqlTypeEnv, DbErr> {
    load_physical_env(conn, None).await
}

/// [`load_physical_sql_type_env`] narrowed to the one live table named
/// `table` (matched without regard to case, as the full snapshot keys it).
///
/// A schema walk checks each `CREATE TABLE IF NOT EXISTS` against the table
/// it names; reading and parsing every table's DDL for each of them made a
/// fresh schema apply quadratic in the number of tables.
///
/// # Arguments
///
/// * `conn` - the connection or transaction the snapshot is read on.
/// * `table` - the table whose physical columns are wanted.
///
/// # Returns
///
/// An environment holding at most `table`, with the same columns the full
/// snapshot would hold for it; empty when no such live table exists.
///
/// # Errors
///
/// Returns [`DbErr`] when the physical catalog query fails.
async fn load_physical_table_env(
    conn: &impl ConnectionTrait,
    table: &str,
) -> Result<SqlTypeEnv, DbErr> {
    load_physical_env(conn, Some(table)).await
}

/// Reads the live physical tables, or only the one named `only`.
///
/// # Errors
///
/// Returns [`DbErr`] when the physical catalog query fails.
async fn load_physical_env(
    conn: &impl ConnectionTrait,
    only: Option<&str>,
) -> Result<SqlTypeEnv, DbErr> {
    let _guard = suspend_execute_row_cap();
    let backend = conn.get_database_backend();
    if backend == sea_orm::DatabaseBackend::Postgres {
        load_physical_postgres(conn, backend, only).await
    } else {
        load_physical_sqlite(conn, backend, only).await
    }
}

/// Catalog snapshot for typed execute.
///
/// Plugin bindings (`session.type_env` empty) see only [`SQL_CATALOG_TABLE`].
/// Host sessions merge live physical tables, then the canonical host schema,
/// so ad-hoc host test tables typecheck without adopting plugin orphans.
///
/// New atomic batches snapshot this in autocommit **before** `BEGIN` so SQLite
/// does not hold a reserved lock across paged catalog/physical loads. Nested
/// execute on an open transaction still snapshots inside that transaction.
///
/// [`catalog_env_remembered`] is the autocommit form that reuses and
/// remembers snapshots. This one runs inside an open transaction, which may
/// hold schema changes that are later rolled back, so it never remembers
/// what it reads. On Postgres it still reuses a remembered snapshot whose
/// key matches the one read in the transaction ([`transaction_snapshot_key`]):
/// the Postgres key digests the very rows the snapshot is built from, so a
/// matching key means the transaction sees the same catalog, whatever it
/// has changed. Parts that miss are read afresh on `conn`.
///
/// # Errors
///
/// Returns [`DbErr`] when the catalog or physical snapshot cannot be loaded.
async fn catalog_env_for_typed(
    conn: &impl ConnectionTrait,
    session: &AtomicSession,
) -> Result<Arc<SqlTypeEnv>, DbErr> {
    let physical = !session.type_env.is_empty();
    let remembered = match transaction_snapshot_key(conn, physical).await {
        Some(key) => memo_lookup(&key),
        None => (None, None),
    };
    let loaded = load_missing(conn, physical, remembered).await?;
    Ok(merge_snapshot(loaded, session))
}

/// [`catalog_env_for_typed`] read in autocommit, before the batch's
/// `BEGIN`, reusing a remembered snapshot.
///
/// The snapshot is remembered per database (a SQLite file, or a Postgres
/// database and schema) under its [`snapshot_key`] and reused while the
/// key is unchanged, so a batch costs one small key read instead of a full
/// reload. The binding catalog and the live physical tables are remembered
/// under keys of their own, so a binding batch (which never reads the
/// physical tables) reads only the catalog's key, and a miss reloads only
/// the part whose key changed.
///
/// # Errors
///
/// Returns [`DbErr`] when the catalog or physical snapshot cannot be loaded.
async fn catalog_env_remembered(
    db: &DatabaseConnection,
    session: &AtomicSession,
) -> Result<Arc<SqlTypeEnv>, DbErr> {
    let physical = !session.type_env.is_empty();
    let loaded = match snapshot_key(db, physical).await {
        Some(key) => match memo_lookup_and_ensure(db, &key).await {
            (Some(catalog), Some(tables)) => (catalog, Some(tables)),
            (Some(catalog), None) if !physical => (catalog, None),
            remembered => load_and_remember(db, physical, key, remembered).await?,
        },
        None => load_missing(db, physical, (None, None)).await?,
    };
    Ok(merge_snapshot(loaded, session))
}

/// [`memo_lookup`], after giving [`ensure_schema_revision`] a chance to
/// install the Postgres schema revision the key shows missing.
async fn memo_lookup_and_ensure(db: &DatabaseConnection, key: &SnapshotKey) -> Remembered {
    ensure_schema_revision(db, key).await;
    memo_lookup(key)
}

/// A loaded snapshot: the binding catalog and, when the caller asked for
/// them, the live physical tables. Both are shared with [`SNAPSHOT_MEMO`],
/// so a batch that reuses them copies nothing.
type Snapshot = (Arc<SqlTypeEnv>, Option<Arc<SqlTypeEnv>>);

/// The parts of a snapshot [`memo_lookup`] found: the binding catalog and
/// the live physical tables, each `None` when it has to be loaded.
type Remembered = (Option<Arc<SqlTypeEnv>>, Option<Arc<SqlTypeEnv>>);

/// The environment a typed batch checks against: the binding catalog
/// alone (shared, not copied), or, when the physical tables were loaded,
/// those tables with the catalog and the session's own types merged over
/// them.
fn merge_snapshot((catalog, physical): Snapshot, session: &AtomicSession) -> Arc<SqlTypeEnv> {
    let Some(tables) = physical else {
        return catalog;
    };
    let mut env = Arc::unwrap_or_clone(tables);
    env.merge(&catalog);
    env.merge(&session.type_env);
    Arc::new(env)
}

/// Loads the snapshot parts a memo miss left out and remembers them under a
/// key that describes the same database state.
///
/// SQLite keys on `schema_version`, which only grows, so a key read just
/// before the load can never come back once a change lands between the
/// two: the parts are stored under the `key` the caller read. Postgres
/// keys on content digests, which can come back (a table created and then
/// dropped by another connection restores them), so there the key and the
/// missing parts are read again inside one read-only `REPEATABLE READ`
/// transaction, which gives both statements the same snapshot. When that
/// transaction cannot start, or its key cannot be read, the snapshot is
/// loaded without being remembered.
///
/// # Arguments
///
/// * `conn` - the autocommit connection the batch runs on.
/// * `physical` - whether the live physical tables are loaded too.
/// * `key` - what [`snapshot_key`] read before the miss.
/// * `remembered` - the parts [`memo_lookup`] found under `key`.
///
/// # Errors
///
/// Returns [`DbErr`] when the catalog or physical snapshot cannot be loaded.
async fn load_and_remember(
    conn: &DatabaseConnection,
    physical: bool,
    key: SnapshotKey,
    remembered: Remembered,
) -> Result<Snapshot, DbErr> {
    if conn.get_database_backend() != sea_orm::DatabaseBackend::Postgres {
        let loaded = load_missing(conn, physical, remembered).await?;
        memo_store(&key, &loaded);
        return Ok(loaded);
    }
    let read_view = (IsolationLevel::RepeatableRead, AccessMode::ReadOnly);
    load_in_read_view(conn, physical, Some(read_view)).await
}

/// Reads the snapshot key and the parts of the snapshot it does not find
/// remembered inside one transaction on `conn`, and remembers them under
/// that key.
///
/// [`load_and_remember`] calls it on Postgres with a read-only
/// `REPEATABLE READ` transaction. It works on any engine [`snapshot_key`]
/// reads, so the SQLite adapter's tests drive it too. When the
/// transaction cannot start, or its key cannot be read, the snapshot is
/// loaded on `conn` and not remembered.
///
/// # Arguments
///
/// * `conn` - the autocommit connection the batch runs on.
/// * `physical` - whether the live physical tables are loaded too.
/// * `read_view` - the isolation level and access mode of the transaction,
///   or `None` for the engine's defaults.
///
/// # Errors
///
/// Returns [`DbErr`] when the catalog or physical snapshot cannot be
/// loaded, or the transaction cannot commit.
#[doc(hidden)]
pub async fn load_in_read_view(
    conn: &DatabaseConnection,
    physical: bool,
    read_view: Option<(IsolationLevel, AccessMode)>,
) -> Result<(Arc<SqlTypeEnv>, Option<Arc<SqlTypeEnv>>), DbErr> {
    let (isolation, access) = read_view.unzip();
    let Ok(txn) = conn.begin_with_config(isolation, access).await else {
        return load_missing(conn, physical, (None, None)).await;
    };
    let Some(key) = snapshot_key(&txn, physical).await else {
        let _ = txn.rollback().await;
        return load_missing(conn, physical, (None, None)).await;
    };
    let loaded = load_missing(&txn, physical, memo_lookup(&key)).await?;
    txn.commit().await?;
    memo_store(&key, &loaded);
    Ok(loaded)
}

/// The binding catalog and, when `physical`, the live physical tables, as
/// [`merge_snapshot`] merges them, reading on `conn` only the parts
/// `remembered` does not already hold.
///
/// # Errors
///
/// Returns [`DbErr`] when a missing part cannot be loaded.
async fn load_missing(
    conn: &impl ConnectionTrait,
    physical: bool,
    (catalog, tables): Remembered,
) -> Result<Snapshot, DbErr> {
    let catalog = match catalog {
        Some(catalog) => catalog,
        None => Arc::new(load_sql_type_env(conn).await?),
    };
    let tables = match (physical, tables) {
        (false, _) => None,
        (true, Some(tables)) => Some(tables),
        (true, None) => Some(Arc::new(load_physical_sql_type_env(conn).await?)),
    };
    Ok((catalog, tables))
}

/// What a SQLite catalog snapshot depends on, read in one statement: the
/// database file, its schema version, and the schema ledger's rows (each
/// table's fingerprint and identity column) with the binding catalog's row
/// count.
///
/// Loading the snapshot reads about a thousand rows and parses every table's
/// `CREATE` statement, which costs far more than most statements it types
/// (about 5 ms against 30 µs for a keyed read), and the guest used to do it
/// before every statement. SQLite bumps `schema_version` on every change to
/// `sqlite_master`, by any connection, and the binding catalog and ledger
/// rows are only written by the companions of a `CREATE` or `DROP` in the
/// same transaction, so the key changes whenever the snapshot would. The
/// ledger rows and catalog count are part of the key as well, so even a
/// ledger row edited without DDL is seen on the next batch. The one key
/// covers the catalog and the physical tables alike.
const SQLITE_SNAPSHOT_KEY_SQL: &str = "SELECT \
    (SELECT file FROM pragma_database_list WHERE name = 'main') AS db_file, \
    (SELECT schema_version FROM pragma_schema_version) AS schema_version, \
    (SELECT count(*) FROM bookclerk_sql_catalog) AS catalog_rows, \
    (SELECT group_concat( \
        length(table_name) || ':' || table_name || \
        length(fingerprint) || ':' || fingerprint || \
        length(ifnull(identity_column, '')) || ':' || ifnull(identity_column, ''), '') \
        FROM bookclerk_sql_schema) AS ledger_rows";

/// What one part of a snapshot (the binding catalog or the live tables)
/// was loaded from, compared whole against what the memo holds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PartKey {
    /// The Postgres schema revision's token, which changes with every
    /// committed change the part could see and never comes back.
    Revision(String),
    /// What the rows the part is built from hold now: on Postgres their
    /// digests, on SQLite the whole [`SQLITE_SNAPSHOT_KEY_SQL`] key.
    Content(String),
}

impl PartKey {
    /// Whether this key is the schema revision's token.
    fn is_revision(&self) -> bool {
        matches!(self, Self::Revision(_))
    }
}

impl std::fmt::Display for PartKey {
    /// `rev:<token>` for a revision, the content key as it is otherwise.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Revision(token) => write!(f, "rev:{token}"),
            Self::Content(key) => f.write_str(key),
        }
    }
}

/// Where the Postgres schema revision stands in one database, as a key
/// read found it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RevisionState {
    /// No `bookclerk_schema_revision` event trigger exists (always the
    /// case on SQLite).
    Absent,
    /// The event trigger exists but is not in force for this read: it was
    /// disabled or altered by someone, or this transaction changed the
    /// schema itself. It is left as it is.
    Idle,
    /// The event trigger is installed as this adapter installs it and its
    /// token keys the snapshot.
    InForce,
}

/// The keys a remembered snapshot of one database is checked against, as
/// [`snapshot_key`] reads them.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SnapshotKey {
    /// The database the snapshot belongs to: a SQLite file path, or the
    /// `postgres:` unit [`POSTGRES_SNAPSHOT_KEY_SQL`] names.
    unit: String,
    /// What the binding catalog was loaded from: the revision when it is in
    /// force and both catalog tables are watched, else the catalog and
    /// ledger digests (on SQLite, its whole key).
    catalog: PartKey,
    /// What the live physical tables were loaded from, when the caller
    /// needs them: the revision when it is in force, else the column digest
    /// (on SQLite, the same key as `catalog`: its `schema_version` covers
    /// both). `None` when they were not asked for, so their key was not
    /// read.
    physical: Option<PartKey>,
    /// Where the Postgres schema revision stands.
    revision: RevisionState,
}

/// The database a snapshot belongs to and the keys it is remembered under,
/// read on `conn` now: [`SQLITE_SNAPSHOT_KEY_SQL`] on SQLite,
/// [`POSTGRES_SNAPSHOT_KEY_SQL`] (or, when `physical` is false,
/// [`POSTGRES_CATALOG_KEY_SQL`], which leaves out the costly column digest)
/// on Postgres. `None` loads the snapshot without the memo.
async fn snapshot_key(conn: &impl ConnectionTrait, physical: bool) -> Option<SnapshotKey> {
    if let Some((unit, key)) = sqlite_snapshot_key(conn).await {
        let tables = physical.then(|| PartKey::Content(key.clone()));
        return Some(SnapshotKey {
            unit,
            catalog: PartKey::Content(key),
            physical: tables,
            revision: RevisionState::Absent,
        });
    }
    postgres_key(conn, physical).await
}

/// [`snapshot_key`] read inside an open Postgres transaction, or `None` on
/// another engine or when the key cannot be read.
///
/// A failed statement aborts a Postgres transaction, and the key's read
/// fails on a library with no catalog yet, so the read runs under a
/// savepoint that is rolled back when it fails. When the savepoint cannot
/// be set (no transaction is open), a failed read leaves nothing to undo.
/// In a transaction that has changed the schema itself (the revision's
/// triggers say so), the key statement skips its digests and answers no
/// key, as a remembered snapshot would miss anyway.
async fn transaction_snapshot_key(
    conn: &impl ConnectionTrait,
    physical: bool,
) -> Option<SnapshotKey> {
    let backend = sea_orm::DatabaseBackend::Postgres;
    if conn.get_database_backend() != backend {
        return None;
    }
    let run = |sql: &'static str| conn.execute_raw(Statement::from_string(backend, sql));
    let savepoint = run("SAVEPOINT bookclerk_sql_snapshot_key").await.is_ok();
    let key = postgres_key(conn, physical).await;
    if savepoint {
        if key.is_none() {
            let _ = run("ROLLBACK TO SAVEPOINT bookclerk_sql_snapshot_key").await;
        }
        let _ = run("RELEASE SAVEPOINT bookclerk_sql_snapshot_key").await;
    }
    key
}

/// The one row `sql` answers on `conn`, read as a snapshot key, or `None`
/// when `conn` is not `backend` or the row cannot be read.
///
/// # Arguments
///
/// * `conn` - the connection the key is read on.
/// * `backend` - the engine `sql` is written for.
/// * `sql` - [`SQLITE_SNAPSHOT_KEY_SQL`], [`POSTGRES_SNAPSHOT_KEY_SQL`] or
///   [`POSTGRES_CATALOG_KEY_SQL`].
async fn snapshot_key_row(
    conn: &impl ConnectionTrait,
    backend: sea_orm::DatabaseBackend,
    sql: &str,
) -> Option<sea_orm::QueryResult> {
    if conn.get_database_backend() != backend {
        return None;
    }
    let _guard = suspend_execute_row_cap();
    let statement = Statement::from_string(backend, sql.to_string());
    conn.query_one_raw(statement).await.ok()?
}

/// The pieces of the Postgres key statements, as literals so that
/// [`POSTGRES_SNAPSHOT_KEY_SQL`] and [`POSTGRES_CATALOG_KEY_SQL`] share one
/// text.
///
/// * `unit` names the database.
/// * `revision` is the [schema revision](SCHEMA_REVISION_INSTALL_SQL) token,
///   `NULL` unless its event trigger and the commit-time constraint trigger
///   are installed exactly as this adapter installs them (events, function,
///   no `WHEN` condition, deferral) and enabled for every session. The
///   token carries both triggers' row versions (`xmin`), so turning either
///   back on after a pause, when schema changes may have gone unrecorded,
///   yields a revision no process has remembered.
/// * `watched` is true when both binding catalog tables of this schema
///   carry the statement trigger that bumps the revision on any row write.
/// * `physical` digests the live columns, `catalog` the binding catalog and
///   ledger rows. Each sits in a `CASE` the revision answers, and Postgres
///   runs such a subquery only when its branch is taken, so with the
///   revision in place the statement reads two tiny catalogs and nothing
///   else. (The planner still plans every branch, about 2 ms here; the
///   driver prepares the statement once per connection, so later batches
///   reuse the plan.)
///
/// The catalog and ledger digests order their rows by `COLLATE "C"`: byte
/// order is total and does not depend on the database's collation, and it
/// sorts several times faster than a linguistic collation.
macro_rules! postgres_key_sql {
    (unit) => {
        "'postgres:' || coalesce(host(inet_server_addr()), 'local') || ':' || \
            coalesce(inet_server_port()::text, '') || '/' || current_database()::text || '/' || \
            coalesce(current_schema()::text, '') AS db_unit"
    };
    (revision) => {
        "(SELECT d.description || '.' || e.xmin::text || '.' || p.xmin::text \
            FROM pg_catalog.pg_event_trigger e \
            JOIN pg_catalog.pg_description d ON d.objoid = e.oid \
            AND d.classoid = 'pg_catalog.pg_event_trigger'::regclass AND d.objsubid = 0 \
            JOIN pg_catalog.pg_trigger p \
            ON p.tgrelid = to_regclass('bookclerk_schema_revision.pending') \
            AND p.tgname = 'bookclerk_schema_revision' AND p.tgenabled = 'A' \
            AND p.tgdeferrable AND p.tginitdeferred \
            AND p.tgtype = 5 AND p.tgqual IS NULL AND p.tgnargs = 0 \
            AND cardinality(p.tgattr::int2[]) = 0 \
            AND p.tgfoid = to_regprocedure('bookclerk_schema_revision.on_commit()') \
            WHERE e.evtname = 'bookclerk_schema_revision' AND e.evtenabled = 'A' \
            AND e.evtevent = 'ddl_command_end' AND e.evttags IS NULL \
            AND e.evtfoid = to_regprocedure('bookclerk_schema_revision.on_ddl()') \
            AND current_setting('bookclerk.schema_changed', true) IS DISTINCT FROM 'on') \
            AS revision"
    };
    (installed) => {
        "EXISTS (SELECT 1 FROM pg_catalog.pg_event_trigger \
            WHERE evtname = 'bookclerk_schema_revision') AS installed"
    };
    (changed) => {
        "coalesce(current_setting('bookclerk.schema_changed', true) = 'on', false) AS changed"
    };
    (watched) => {
        "(SELECT count(*) FROM pg_catalog.pg_trigger g \
            WHERE g.tgname = 'bookclerk_schema_revision' AND g.tgenabled = 'A' \
            AND g.tgtype = 60 AND g.tgqual IS NULL AND g.tgnargs = 0 \
            AND cardinality(g.tgattr::int2[]) = 0 \
            AND g.tgfoid = to_regprocedure('bookclerk_schema_revision.on_write()') \
            AND g.tgrelid IN (to_regclass('bookclerk_sql_catalog'), \
                to_regclass('bookclerk_sql_schema'))) = 2 AS watched"
    };
    (catalog) => {
        "CASE WHEN NOT r.changed AND (r.revision IS NULL OR NOT r.watched) THEN \
            (SELECT encode(sha256(convert_to(coalesce(string_agg( \
            table_name || chr(31) || column_name || chr(31) || ordinal::text || chr(31) || \
            sql_type, chr(30) ORDER BY table_name COLLATE \"C\", ordinal, \
            column_name COLLATE \"C\"), ''), 'UTF8')), 'hex') \
            FROM bookclerk_sql_catalog) END AS catalog_digest, \
        CASE WHEN NOT r.changed AND (r.revision IS NULL OR NOT r.watched) THEN \
            (SELECT encode(sha256(convert_to(coalesce(string_agg( \
            table_name || chr(31) || fingerprint || chr(31) || coalesce(identity_column, ''), \
            chr(30) ORDER BY table_name COLLATE \"C\"), ''), 'UTF8')), 'hex') \
            FROM bookclerk_sql_schema) END AS ledger_digest"
    };
    (physical) => {
        "CASE WHEN NOT r.changed AND r.revision IS NULL THEN \
            (SELECT encode(sha256(convert_to(coalesce(string_agg( \
            c.oid::text || chr(31) || c.relname::text || chr(31) || a.attnum::text || chr(31) || \
            a.attname::text || chr(31) || t.typname::text, chr(30) ORDER BY c.oid, a.attnum), ''), \
            'UTF8')), 'hex') \
            FROM pg_catalog.pg_class c \
            JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
            JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid \
            JOIN pg_catalog.pg_type t ON t.oid = a.atttypid \
            WHERE n.nspname = current_schema() AND c.relkind IN ('r', 'p') \
            AND a.attnum > 0 AND NOT a.attisdropped) END AS physical_digest"
    };
    (from) => {
        " FROM (SELECT "
    };
}

/// What a Postgres catalog snapshot depends on, read in one statement: the
/// server, database and schema it lives in, and either the database's
/// schema revision or digests of the live columns of that schema's tables,
/// the binding catalog's rows and the schema ledger's rows.
///
/// Where the [schema revision](SCHEMA_REVISION_INSTALL_SQL) is installed,
/// it is the key: an event trigger replaces it with a fresh random token in
/// the same transaction as every DDL command any connection runs, and a
/// statement trigger on each binding catalog table does the same for row
/// writes, so the token changes with every change the snapshot could see,
/// rolls back with it, and never comes back. When the catalog tables of
/// this schema lack their statement triggers, the catalog part falls back
/// to its digests while the physical part keeps the revision.
///
/// Without the revision, Postgres has no `schema_version` counter, so the
/// key digests the rows the snapshot is built from instead: every column's
/// table, position, name and type as `pg_catalog` holds them (what
/// [`load_physical_postgres`] reads), and every catalog and ledger row
/// field the binding catalog keeps. Any change by any connection to those
/// rows (a table created, dropped or renamed, a column added, dropped,
/// renamed or retyped, a catalog or ledger row edited with or without DDL)
/// changes a digest. Changes outside them, such as an index, view or
/// constraint, leave the key alone, as they leave the snapshot alone. A
/// digest can come back when a change is undone, so after a miss
/// [`load_and_remember`] reads the key and the snapshot in one transaction.
/// SHA-256 rather than MD5, so a server in FIPS mode still answers. The
/// column digest costs most of the statement (it walks `pg_attribute` for
/// every column of the schema), so a batch that needs only the binding
/// catalog reads [`POSTGRES_CATALOG_KEY_SQL`] instead.
///
/// The `db` part keeps two libraries apart in the process memo: the
/// server address and port (`local` over a Unix socket), the database and
/// the schema (`current_schema()` is also what the physical load reads).
const POSTGRES_SNAPSHOT_KEY_SQL: &str = concat!(
    "SELECT ",
    postgres_key_sql!(unit),
    ", r.revision, r.watched, r.installed, r.changed, ",
    postgres_key_sql!(physical),
    ", ",
    postgres_key_sql!(catalog),
    postgres_key_sql!(from),
    postgres_key_sql!(revision),
    ", ",
    postgres_key_sql!(watched),
    ", ",
    postgres_key_sql!(installed),
    ", ",
    postgres_key_sql!(changed),
    ") r"
);

/// [`POSTGRES_SNAPSHOT_KEY_SQL`] without the column digest: the key of the
/// binding catalog alone, which is all a plugin binding's batch types
/// against.
const POSTGRES_CATALOG_KEY_SQL: &str = concat!(
    "SELECT ",
    postgres_key_sql!(unit),
    ", r.revision, r.watched, r.installed, r.changed, ",
    postgres_key_sql!(catalog),
    postgres_key_sql!(from),
    postgres_key_sql!(revision),
    ", ",
    postgres_key_sql!(watched),
    ", ",
    postgres_key_sql!(installed),
    ", ",
    postgres_key_sql!(changed),
    ") r"
);

/// Installs the Postgres schema revision the key statements read: a fresh
/// random token, kept as the comment of the `bookclerk_schema_revision`
/// event trigger and replaced in the same transaction as every DDL command
/// (`ddl_command_end`) any role runs in the database.
///
/// The event trigger (and the catalog tables' statement triggers,
/// [`SCHEMA_REVISION_WATCH_SQL`]) only mark the transaction in
/// `bookclerk_schema_revision.pending`; a deferred constraint trigger on
/// that table writes the new token when the transaction commits, once per
/// transaction. Writing the token takes a lock on the event trigger that
/// is held until commit, and taking it last means two transactions running
/// DDL on different tables can never deadlock on it. A transaction that
/// rolls back takes its mark and token with it. Read-only transactions
/// are not marked (they cannot change a persistent table).
///
/// Marking also sets the transaction-local `bookclerk.schema_changed`
/// setting, and the key statements read no revision while it is on: inside
/// a transaction that has changed the schema itself, the token still names
/// the state before that change, so a key read there
/// ([`transaction_snapshot_key`]) falls back to the digests, which describe
/// what the transaction sees.
///
/// The token lives in `pg_description` rather than a table so the key
/// statements only name system catalogs and stay valid on a database that
/// never had it installed. Both triggers are `ENABLE ALWAYS`, so a session
/// with `session_replication_role = replica` still fires them; the key
/// statements check that state, the event, the functions, the deferral and
/// that there is no tag filter, and read the digests whenever any of that
/// differs. Event triggers never fire for commands on event triggers
/// themselves, so the comment the commit trigger writes cannot recurse.
///
/// The script creates the triggers and enables them for every session
/// only when they do not exist yet: a trigger an operator has disabled or
/// changed is left as it is (the key statements then read the digests).
/// It refuses a `bookclerk_schema_revision` schema or `pending` table that
/// a role other than a superuser owns, since the functions write to it as
/// their superuser owner. It ends by writing a first token.
///
/// Only a superuser may create an event trigger, so this runs only when
/// the adapter's role is one; the functions are `SECURITY DEFINER` with
/// `search_path` fixed to `pg_catalog, pg_temp` (so a temporary table
/// cannot stand in for a catalog) and every name qualified, and only
/// `on_write()` is executable by other roles,
/// so a library role that is not a superuser can watch its own catalog
/// tables once an operator has installed this. The statements run in one
/// transaction under a transaction-scoped advisory lock, so two adapters
/// starting together do not race.
pub const SCHEMA_REVISION_INSTALL_SQL: &[&str] = &[
    r#"SELECT pg_advisory_xact_lock(hashtext('bookclerk_schema_revision'))"#,
    r#"CREATE SCHEMA IF NOT EXISTS bookclerk_schema_revision"#,
    r#"CREATE TABLE IF NOT EXISTS bookclerk_schema_revision.pending (txid xid8 PRIMARY KEY)"#,
    r#"DO $owner$
BEGIN
    IF NOT (SELECT r.rolsuper FROM pg_catalog.pg_namespace n
            JOIN pg_catalog.pg_roles r ON r.oid = n.nspowner
            WHERE n.nspname = 'bookclerk_schema_revision')
        OR NOT (SELECT r.rolsuper FROM pg_catalog.pg_class c
            JOIN pg_catalog.pg_roles r ON r.oid = c.relowner
            WHERE c.oid = 'bookclerk_schema_revision.pending'::pg_catalog.regclass) THEN
        RAISE EXCEPTION 'bookclerk_schema_revision is owned by a role that is not a superuser';
    END IF;
END $owner$"#,
    r#"CREATE OR REPLACE FUNCTION bookclerk_schema_revision.mark() RETURNS void
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $mark$
BEGIN
    PERFORM pg_catalog.set_config('bookclerk.schema_changed', 'on', true);
    IF pg_catalog.current_setting('transaction_read_only') = 'off' THEN
        INSERT INTO bookclerk_schema_revision.pending (txid)
            VALUES (pg_catalog.pg_current_xact_id()) ON CONFLICT DO NOTHING;
    END IF;
END $mark$"#,
    r#"CREATE OR REPLACE FUNCTION bookclerk_schema_revision.on_ddl() RETURNS event_trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $ddl$
BEGIN
    PERFORM bookclerk_schema_revision.mark();
END $ddl$"#,
    r#"CREATE OR REPLACE FUNCTION bookclerk_schema_revision.on_write() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $write$
BEGIN
    PERFORM bookclerk_schema_revision.mark();
    RETURN NULL;
END $write$"#,
    r#"CREATE OR REPLACE FUNCTION bookclerk_schema_revision.on_commit() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $commit$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_catalog.pg_event_trigger
            WHERE evtname = 'bookclerk_schema_revision') THEN
        EXECUTE pg_catalog.format('COMMENT ON EVENT TRIGGER bookclerk_schema_revision IS %L',
            pg_catalog.gen_random_uuid()::text);
    END IF;
    DELETE FROM bookclerk_schema_revision.pending WHERE txid = NEW.txid;
    RETURN NULL;
END $commit$"#,
    r#"REVOKE ALL ON FUNCTION bookclerk_schema_revision.mark() FROM PUBLIC"#,
    r#"REVOKE ALL ON FUNCTION bookclerk_schema_revision.on_ddl() FROM PUBLIC"#,
    r#"REVOKE ALL ON FUNCTION bookclerk_schema_revision.on_commit() FROM PUBLIC"#,
    r#"REVOKE ALL ON TABLE bookclerk_schema_revision.pending FROM PUBLIC"#,
    r#"GRANT USAGE ON SCHEMA bookclerk_schema_revision TO PUBLIC"#,
    r#"GRANT EXECUTE ON FUNCTION bookclerk_schema_revision.on_write() TO PUBLIC"#,
    r#"DO $install$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_catalog.pg_trigger
            WHERE tgname = 'bookclerk_schema_revision'
            AND tgrelid = 'bookclerk_schema_revision.pending'::pg_catalog.regclass) THEN
        CREATE CONSTRAINT TRIGGER bookclerk_schema_revision
            AFTER INSERT ON bookclerk_schema_revision.pending
            DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
            EXECUTE FUNCTION bookclerk_schema_revision.on_commit();
        ALTER TABLE bookclerk_schema_revision.pending
            ENABLE ALWAYS TRIGGER bookclerk_schema_revision;
    END IF;
    IF NOT EXISTS (SELECT 1 FROM pg_catalog.pg_event_trigger
            WHERE evtname = 'bookclerk_schema_revision') THEN
        CREATE EVENT TRIGGER bookclerk_schema_revision ON ddl_command_end
            EXECUTE FUNCTION bookclerk_schema_revision.on_ddl();
        ALTER EVENT TRIGGER bookclerk_schema_revision ENABLE ALWAYS;
    END IF;
    EXECUTE pg_catalog.format('COMMENT ON EVENT TRIGGER bookclerk_schema_revision IS %L',
        pg_catalog.gen_random_uuid()::text);
END $install$"#,
];

/// Puts the statement trigger that bumps the schema revision on both
/// binding catalog tables of the current schema (those that exist),
/// enabled for every session. Runs only where [`SCHEMA_REVISION_INSTALL_SQL`] is installed,
/// by the tables' owner; creating the triggers is DDL, so it bumps the
/// revision itself.
pub const SCHEMA_REVISION_WATCH_SQL: &[&str] = &[r#"DO $watch$
DECLARE
    watched text;
BEGIN
    FOREACH watched IN ARRAY ARRAY['bookclerk_sql_catalog', 'bookclerk_sql_schema'] LOOP
        IF to_regclass(watched) IS NOT NULL THEN
            EXECUTE format('CREATE OR REPLACE TRIGGER bookclerk_schema_revision
                AFTER INSERT OR UPDATE OR DELETE OR TRUNCATE ON %I
                FOR EACH STATEMENT EXECUTE FUNCTION bookclerk_schema_revision.on_write()',
                watched);
            EXECUTE format('ALTER TABLE %I ENABLE ALWAYS TRIGGER bookclerk_schema_revision',
                watched);
        END IF;
    END LOOP;
END $watch$"#];

/// The database and [`POSTGRES_SNAPSHOT_KEY_SQL`] key of the snapshot
/// `conn` sees now, or `None` when the snapshot is loaded without the memo:
/// the connection is not Postgres, or the key cannot be read (a library
/// with no catalog or ledger yet).
///
/// Read in autocommit by the memo: a failed key read inside a Postgres
/// transaction aborts it (inside one, [`transaction_snapshot_key`] reads it
/// under a savepoint).
#[doc(hidden)]
pub async fn postgres_snapshot_key(conn: &impl ConnectionTrait) -> Option<(String, String)> {
    let key = postgres_key(conn, true).await?;
    let physical = key.physical?;
    Some((key.unit, format!("{physical}:{}", key.catalog)))
}

/// The [`SnapshotKey`] of a Postgres snapshot, read with
/// [`POSTGRES_SNAPSHOT_KEY_SQL`] when `physical`, else with
/// [`POSTGRES_CATALOG_KEY_SQL`]; `None` when `conn` is not Postgres, a
/// cell is missing, or the transaction has changed the schema itself.
async fn postgres_key(conn: &impl ConnectionTrait, physical: bool) -> Option<SnapshotKey> {
    let postgres = sea_orm::DatabaseBackend::Postgres;
    let sql = if physical {
        POSTGRES_SNAPSHOT_KEY_SQL
    } else {
        POSTGRES_CATALOG_KEY_SQL
    };
    let row = snapshot_key_row(conn, postgres, sql).await?;
    let flags = KeyFlags {
        watched: query_result_bool(&row, "watched"),
        installed: query_result_bool(&row, "installed"),
        changed: query_result_bool(&row, "changed"),
    };
    postgres_key_from_cells(|name| query_result_text(&row, name), flags, physical)
}

/// The boolean cells of a Postgres key row.
#[derive(Debug, Clone, Copy, Default)]
struct KeyFlags {
    /// Both binding catalog tables carry the revision's statement trigger.
    watched: bool,
    /// The revision's event trigger exists, in force or not.
    installed: bool,
    /// The current transaction has changed the schema itself.
    changed: bool,
}

/// The [`SnapshotKey`] [`postgres_key`] builds from the cells of its row,
/// which `cell` reads by column name.
///
/// With a `revision` token, the physical key is [`PartKey::Revision`], and
/// so is the catalog key when the catalog tables are watched; otherwise
/// the catalog key is the catalog and ledger digests joined and the
/// physical key the column digest.
///
/// # Returns
///
/// `None` when the transaction has changed the schema itself (the
/// statement skipped its digests), or when any cell the key needs is empty
/// (a missing or `NULL` cell reads as empty), so a row the server could
/// not fully answer never keys the memo.
fn postgres_key_from_cells(
    cell: impl Fn(&str) -> String,
    flags: KeyFlags,
    physical: bool,
) -> Option<SnapshotKey> {
    let unit = cell("db_unit");
    if unit.is_empty() || flags.changed {
        return None;
    }
    let token = Some(cell("revision")).filter(|token| !token.is_empty());
    let revision = match (&token, flags.installed) {
        (Some(_), _) => RevisionState::InForce,
        (None, true) => RevisionState::Idle,
        (None, false) => RevisionState::Absent,
    };
    let catalog = match &token {
        Some(token) if flags.watched => PartKey::Revision(token.clone()),
        _ => {
            let digests = ["catalog_digest", "ledger_digest"].map(&cell);
            if digests.iter().any(String::is_empty) {
                return None;
            }
            PartKey::Content(digests.join(":"))
        }
    };
    let tables = match (physical, token) {
        (false, _) => None,
        (true, Some(token)) => Some(PartKey::Revision(token)),
        (true, None) => Some(cell("physical_digest"))
            .filter(|digest| !digest.is_empty())
            .map(PartKey::Content),
    };
    if physical && tables.is_none() {
        return None;
    }
    Some(SnapshotKey {
        unit,
        catalog,
        physical: tables,
        revision,
    })
}

/// What [`ensure_schema_revision`] last did for one database, by
/// [`SnapshotKey::unit`]: when it last tried, so a database that cannot
/// take the revision is not asked again on every batch.
static SCHEMA_REVISION_TRIED: std::sync::Mutex<Option<HashMap<String, Instant>>> =
    std::sync::Mutex::new(None);

/// How long [`ensure_schema_revision`] waits before trying a database
/// again (a library restored into fresh tables loses its statement
/// triggers; an operator may install the event trigger later).
const SCHEMA_REVISION_RETRY: std::time::Duration = std::time::Duration::from_secs(60);

/// Installs what the Postgres schema revision still lacks for `key.unit`,
/// at most once a minute per database: the event trigger
/// ([`SCHEMA_REVISION_INSTALL_SQL`]) when none exists and the role is a
/// superuser, then the catalog tables' statement triggers
/// ([`SCHEMA_REVISION_WATCH_SQL`]). An event trigger that exists but is
/// not in force (disabled or altered by an operator) is left alone.
///
/// Runs in autocommit on `conn`, each list of statements in a transaction
/// of its own whose lock and statement waits are bounded
/// ([`run_script_in_transaction`]), so a batch never waits long behind a
/// transaction that holds a catalog table. A failure leaves the database
/// as it was, and the key statements read the digests until the next try:
/// the revision is an optimization, never a requirement.
///
/// # Arguments
///
/// * `conn` - the autocommit connection the batch runs on.
/// * `key` - the key [`postgres_key`] just read, which says where the
///   revision stands and whether the catalog is watched.
async fn ensure_schema_revision(conn: &DatabaseConnection, key: &SnapshotKey) {
    let needed = match key.revision {
        RevisionState::InForce => !key.catalog.is_revision(),
        RevisionState::Absent => true,
        RevisionState::Idle => false,
    };
    if !needed || conn.get_database_backend() != sea_orm::DatabaseBackend::Postgres {
        return;
    }
    {
        let Ok(mut tried) = SCHEMA_REVISION_TRIED.lock() else {
            return;
        };
        let tried = tried.get_or_insert_with(HashMap::new);
        if tried
            .get(&key.unit)
            .is_some_and(|at| at.elapsed() < SCHEMA_REVISION_RETRY)
        {
            return;
        }
        if tried.len() >= SNAPSHOT_MEMO_FILES {
            tried.clear();
        }
        tried.insert(key.unit.clone(), Instant::now());
    }
    // A failure (no right to create triggers, a lock it could not get in
    // time, a race with another installer) leaves the digests in charge
    // until the next try.
    let _ = install_schema_revision(conn, key.revision).await;
}

/// Whether the `bookclerk_schema_revision` event trigger exists, read on
/// its own (it names no library table, so it answers before the catalog
/// tables exist).
const SCHEMA_REVISION_STATE_SQL: &str = concat!("SELECT ", postgres_key_sql!(installed));

/// Installs the Postgres schema revision on the database `conn` reaches,
/// as [`ensure_schema_revision`] does but now and whatever it tried before:
/// the event trigger when none exists, then the watch on the catalog
/// tables.
///
/// # Errors
///
/// Returns [`DbErr`] when the event trigger is missing and the role is not
/// a superuser, or when a statement fails.
#[doc(hidden)]
pub async fn postgres_install_schema_revision(conn: &DatabaseConnection) -> Result<(), DbErr> {
    let statement = Statement::from_string(
        sea_orm::DatabaseBackend::Postgres,
        SCHEMA_REVISION_STATE_SQL,
    );
    let installed = conn
        .query_one_raw(statement)
        .await?
        .is_some_and(|row| query_result_bool(&row, "installed"));
    let state = if installed {
        RevisionState::Idle
    } else {
        RevisionState::Absent
    };
    install_schema_revision(conn, state).await
}

/// Runs [`SCHEMA_REVISION_INSTALL_SQL`] when the event trigger is
/// [`RevisionState::Absent`], then [`SCHEMA_REVISION_WATCH_SQL`], each in a
/// transaction of its own.
///
/// # Errors
///
/// Returns [`DbErr`] when the event trigger has to be installed and the
/// role is not a superuser, or when a statement fails.
async fn install_schema_revision(
    conn: &DatabaseConnection,
    state: RevisionState,
) -> Result<(), DbErr> {
    match state {
        RevisionState::Absent => {
            if !postgres_role_is_superuser(conn).await {
                return Err(DbErr::Custom(
                    "unavailable: only a superuser can install the schema revision".into(),
                ));
            }
            run_script_in_transaction(conn, SCHEMA_REVISION_INSTALL_SQL).await?;
        }
        RevisionState::Idle | RevisionState::InForce => {}
    }
    run_script_in_transaction(conn, SCHEMA_REVISION_WATCH_SQL).await
}

/// Whether the role `conn` runs as is a Postgres superuser (false when it
/// cannot be told).
async fn postgres_role_is_superuser(conn: &DatabaseConnection) -> bool {
    let statement = Statement::from_string(
        sea_orm::DatabaseBackend::Postgres,
        "SELECT current_setting('is_superuser') = 'on' AS superuser",
    );
    match conn.query_one_raw(statement).await {
        Ok(Some(row)) => query_result_bool(&row, "superuser"),
        _ => false,
    }
}

/// Runs the statements of `script` in order, in one transaction on `conn`,
/// rolling it back on the first failure.
///
/// The transaction gives up on a lock after 2 s and on a statement after
/// 10 s, so an install that runs before a batch never stalls it (or the
/// writers queued behind its lock request) for long.
///
/// # Errors
///
/// Returns [`DbErr`] when a statement fails or the transaction cannot
/// commit.
async fn run_script_in_transaction(
    conn: &DatabaseConnection,
    script: &[&str],
) -> Result<(), DbErr> {
    let backend = conn.get_database_backend();
    let txn = conn.begin().await?;
    let bounds = [
        "SET LOCAL lock_timeout = '2s'",
        "SET LOCAL statement_timeout = '10s'",
    ];
    for statement in bounds.iter().chain(script) {
        if let Err(err) = txn
            .execute_raw(Statement::from_string(backend, *statement))
            .await
        {
            let _ = txn.rollback().await;
            return Err(err);
        }
    }
    txn.commit().await
}

/// The database file and [`SQLITE_SNAPSHOT_KEY_SQL`] key of the snapshot
/// `conn` sees now, or `None` when the snapshot is loaded without the memo:
/// the connection is not SQLite, the database has no file (in-memory), or
/// the key cannot be read (a library with no catalog yet).
#[doc(hidden)]
pub async fn sqlite_snapshot_key(conn: &impl ConnectionTrait) -> Option<(String, String)> {
    let sqlite = sea_orm::DatabaseBackend::Sqlite;
    let row = snapshot_key_row(conn, sqlite, SQLITE_SNAPSHOT_KEY_SQL).await?;
    let file = query_result_text(&row, "db_file");
    if file.is_empty() {
        return None;
    }
    let version = query_result_i64(&row, "schema_version")?;
    let catalog_rows = query_result_i64(&row, "catalog_rows")?;
    let ledger = query_result_text(&row, "ledger_rows");
    Some((file, format!("{version}:{catalog_rows}:{ledger}")))
}

/// The snapshot parts [`catalog_env_remembered`] last loaded for one
/// database (a SQLite file or a Postgres schema), each with the key it was
/// loaded under.
#[derive(Default)]
struct SnapshotMemo {
    /// The binding catalog, under [`SnapshotKey::catalog`].
    catalog: Option<(PartKey, Arc<SqlTypeEnv>)>,
    /// The live physical tables, under [`SnapshotKey::physical`], once a
    /// host batch has loaded them.
    physical: Option<(PartKey, Arc<SqlTypeEnv>)>,
}

/// Most databases [`SNAPSHOT_MEMO`] remembers (the library and the
/// plugins' own databases); past this it starts over.
const SNAPSHOT_MEMO_FILES: usize = 64;

/// The process's [`SnapshotMemo`]s, by database (a SQLite file path, or
/// the `postgres:` unit [`postgres_snapshot_key`] names).
static SNAPSHOT_MEMO: std::sync::Mutex<Option<HashMap<String, SnapshotMemo>>> =
    std::sync::Mutex::new(None);

/// The remembered parts of `key.unit`'s snapshot whose keys match `key`:
/// the catalog when [`SnapshotKey::catalog`] matches, the physical tables
/// when [`SnapshotKey::physical`] was read and matches.
fn memo_lookup(key: &SnapshotKey) -> Remembered {
    let Ok(memo) = SNAPSHOT_MEMO.lock() else {
        return (None, None);
    };
    let Some(entry) = memo.as_ref().and_then(|memo| memo.get(&key.unit)) else {
        return (None, None);
    };
    let catalog = entry
        .catalog
        .as_ref()
        .filter(|(at, _)| *at == key.catalog)
        .map(|(_, env)| Arc::clone(env));
    let physical = key.physical.as_ref().and_then(|wanted| {
        entry
            .physical
            .as_ref()
            .filter(|(at, _)| at == wanted)
            .map(|(_, env)| Arc::clone(env))
    });
    (catalog, physical)
}

/// Remembers `loaded` as `key.unit`'s snapshot: the catalog under
/// [`SnapshotKey::catalog`], and the physical tables, when loaded, under
/// [`SnapshotKey::physical`]. Physical tables an earlier host batch loaded
/// stay when this load did not read them; their own key still checks them.
fn memo_store(key: &SnapshotKey, (catalog, physical): &Snapshot) {
    let Ok(mut memo) = SNAPSHOT_MEMO.lock() else {
        return;
    };
    let units = memo.get_or_insert_with(HashMap::new);
    if units.len() >= SNAPSHOT_MEMO_FILES && !units.contains_key(&key.unit) {
        units.clear();
    }
    let entry = units.entry(key.unit.clone()).or_default();
    entry.catalog = Some((key.catalog.clone(), Arc::clone(catalog)));
    if let (Some(at), Some(tables)) = (&key.physical, physical) {
        entry.physical = Some((at.clone(), Arc::clone(tables)));
    }
}

/// # Errors
///
/// Returns [`DbErr`] when `sqlite_master` cannot be queried.
async fn load_physical_sqlite(
    conn: &impl ConnectionTrait,
    backend: sea_orm::DatabaseBackend,
    only: Option<&str>,
) -> Result<SqlTypeEnv, DbErr> {
    const ALL: &str = "SELECT name, sql FROM sqlite_master WHERE type = 'table' \
                       AND name NOT LIKE 'sqlite_%'";
    let statement = match only {
        None => Statement::from_string(backend, ALL.to_string()),
        Some(table) => Statement::from_sql_and_values(
            backend,
            format!("{ALL} AND lower(name) = lower(?)"),
            [SeaValue::from(table.to_string())],
        ),
    };
    let rows = conn.query_all_raw(statement).await?;
    let mut env = SqlTypeEnv::new();
    for row in rows {
        let name = query_result_text(&row, "name");
        let ddl = query_result_text(&row, "sql");
        if name.is_empty() || !portable_physical_ident(&name) {
            continue;
        }
        if let Some(schema) = parse_create_table_schema(&ddl) {
            env.insert_table(schema.table, schema.columns);
            continue;
        }
        match sqlite_pragma_columns(conn, backend, &name).await {
            Ok(cols) if !cols.is_empty() => env.insert_table(name, cols),
            Ok(_) => {}
            Err(err) => {
                return Err(DbErr::Custom(format!(
                    "unavailable: declared types for {name} could not be loaded: {err}"
                )));
            }
        }
    }
    Ok(env)
}

fn sql_string_literal(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// # Errors
///
/// Returns [`DbErr`] when `PRAGMA table_info` fails.
async fn sqlite_pragma_columns(
    conn: &impl ConnectionTrait,
    backend: sea_orm::DatabaseBackend,
    table: &str,
) -> Result<Vec<(String, SqlType)>, DbErr> {
    let sql = format!(
        "SELECT name, type FROM pragma_table_info({})",
        sql_string_literal(table)
    );
    let rows = conn
        .query_all_raw(Statement::from_string(backend, sql))
        .await?;
    let mut cols = Vec::with_capacity(rows.len());
    for row in rows {
        let name = query_result_text(&row, "name");
        let ty_name = query_result_text(&row, "type");
        if name.is_empty() {
            continue;
        }
        let Some(ty) = declared_sql_type(&ty_name) else {
            continue;
        };
        cols.push((name, ty));
    }
    Ok(cols)
}

fn portable_physical_ident(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b.len() <= bookclerk_plugin_abi::SQL_V1_MAX_IDENT_BYTES
        && matches!(b[0], b'A'..=b'Z' | b'a'..=b'z' | b'_')
        && b[1..]
            .iter()
            .all(|c| matches!(c, b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'_'))
}

fn declared_sql_type(ty: &str) -> Option<SqlType> {
    let t = ty.trim().to_ascii_lowercase();
    if let Some(parsed) = SqlType::from_column_ident(&t) {
        return Some(parsed);
    }
    let head = t.split(|c: char| c == '(' || c.is_whitespace()).next()?;
    SqlType::from_column_ident(head)
}

/// # Errors
///
/// Returns [`DbErr`] when `pg_catalog` cannot be queried.
async fn load_physical_postgres(
    conn: &impl ConnectionTrait,
    backend: sea_orm::DatabaseBackend,
    only: Option<&str>,
) -> Result<SqlTypeEnv, DbErr> {
    const SELECT: &str = "SELECT c.relname::text AS table_name, a.attname::text AS column_name, \
                          t.typname::text AS data_type \
                          FROM pg_catalog.pg_class c \
                          JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
                          JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid \
                          JOIN pg_catalog.pg_type t ON t.oid = a.atttypid \
                          WHERE n.nspname = current_schema() AND c.relkind IN ('r', 'p') \
                          AND a.attnum > 0 AND NOT a.attisdropped";
    const ORDER: &str = "ORDER BY c.relname, a.attnum";
    let statement = match only {
        None => Statement::from_string(backend, format!("{SELECT} {ORDER}")),
        Some(table) => Statement::from_sql_and_values(
            backend,
            format!("{SELECT} AND lower(c.relname::text) = lower($1) {ORDER}"),
            [SeaValue::from(table.to_string())],
        ),
    };
    let rows = conn.query_all_raw(statement).await?;
    let mut env = SqlTypeEnv::new();
    for row in rows {
        let table = query_result_text(&row, "table_name");
        let column = query_result_text(&row, "column_name");
        let ty_name = query_result_text(&row, "data_type");
        if table.is_empty()
            || column.is_empty()
            || !portable_physical_ident(&table)
            || !portable_physical_ident(&column)
        {
            continue;
        }
        let Some(ty) = postgres_typname_to_sql_type(&ty_name) else {
            continue;
        };
        env.insert_column(&table, &column, ty);
    }
    Ok(env)
}

/// # Errors
///
/// Returns [`DbErr`] when a stamped proof is not bound to its SQL.
fn proofs_for_request(
    _catalog: &SqlTypeEnv,
    req: &ExecuteRequest,
    stamped: &[ResolvedStatement],
    _require_stamped: bool,
) -> Result<Vec<ResolvedStatement>, DbErr> {
    if stamped.len() != req.statements.len() {
        return Err(DbErr::Custom(
            "host execute envelope proofs must match statement count".into(),
        ));
    }
    for (stmt, proof) in req.statements.iter().zip(stamped.iter()) {
        assert_proof_matches_sql(proof, stmt.sql.trim())
            .map_err(|err| DbErr::Custom(err.to_string()))?;
    }
    Ok(stamped.to_vec())
}

/// After [`expand_host_schema_execute_request`], proofs stay 1:1 with the
/// **wire** request. Expanded companions / split DDL get hash-bound empty
/// proofs; the version marker keeps the last wire proof when the SQL matches.
///
/// # Errors
///
/// Returns when wire proofs cannot be produced for `wire`.
fn proofs_after_adapter_expand(
    catalog: &SqlTypeEnv,
    wire: &ExecuteRequest,
    expanded: &ExecuteRequest,
    stamped: &[ResolvedStatement],
    require_stamped: bool,
) -> Result<Vec<ResolvedStatement>, DbErr> {
    let wire_proofs = proofs_for_request(catalog, wire, stamped, require_stamped)?;
    if expanded.statements.len() == wire.statements.len() {
        return Ok(wire_proofs);
    }
    let mut out = Vec::with_capacity(expanded.statements.len());
    let last = expanded.statements.len().saturating_sub(1);
    for (i, stmt) in expanded.statements.iter().enumerate() {
        if i == last {
            if let Some(proof) = wire_proofs.last() {
                if assert_proof_matches_sql(proof, stmt.sql.trim()).is_ok() {
                    out.push(proof.clone());
                    continue;
                }
            }
        }
        out.push(ResolvedStatement::bound_empty(stmt.sql.trim()));
    }
    Ok(out)
}

/// Stamps 1:1 proofs for host-authored canonical SQL (planner / SeaORM).
///
/// Host companion SQL (`PRAGMA`, identity functions, DDL) gets a hash-bound
/// empty proof. Canonical DML is typed against bookkeeping + catalog tables
/// plus `catalog`.
///
/// # Errors
///
/// Returns [`DbErr::Custom`] when typecheck fails.
pub fn stamp_host_proofs(
    req: &ExecuteRequest,
    catalog: &SqlTypeEnv,
) -> Result<Vec<ResolvedStatement>, DbErr> {
    stamp_host_proofs_with(req, &StampCatalog::new(catalog))
}

/// A catalog merged with the host's bookkeeping tables, ready to stamp
/// proofs against.
///
/// [`stamp_host_proofs`] builds one for every request, which copies the
/// whole catalog; a caller that stamps many requests against the same
/// catalog (the host library schema, fixed for the life of the binary)
/// builds it once and calls [`stamp_host_proofs_with`] instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StampCatalog {
    /// `catalog` merged over [`bookkeeping_type_env`].
    env: SqlTypeEnv,
}

impl StampCatalog {
    /// Merges `catalog` over the host bookkeeping tables.
    #[must_use]
    pub fn new(catalog: &SqlTypeEnv) -> Self {
        Self {
            env: type_env_with_bookkeeping(catalog),
        }
    }
}

/// [`stamp_host_proofs`] against an already prepared [`StampCatalog`].
///
/// # Errors
///
/// Returns [`DbErr::Custom`] when typecheck fails.
pub fn stamp_host_proofs_with(
    req: &ExecuteRequest,
    catalog: &StampCatalog,
) -> Result<Vec<ResolvedStatement>, DbErr> {
    proofs_for_host_plan(req, &catalog.env)
}

/// Host-stamped [`AdapterExecuteRequest`] for first-party adapter execute.
///
/// Desugars canonical SQL exactly once (`ORDER BY NULLS`, `NULLIF`) so proofs
/// bind to the same text that crosses the adapter boundary. Adapters must not
/// call this.
///
/// # Errors
///
/// Returns [`DbErr::Custom`] when typecheck fails, proofs do not bind, or a
/// TEXT SQL/bind contains U+0000.
pub fn stamp_adapter_execute(
    request: ExecuteRequest,
    catalog: &SqlTypeEnv,
) -> Result<AdapterExecuteRequest, DbErr> {
    stamp_adapter_execute_with(request, &StampCatalog::new(catalog))
}

/// [`stamp_adapter_execute`] against an already prepared [`StampCatalog`].
///
/// # Errors
///
/// Returns [`DbErr::Custom`] when typecheck fails, proofs do not bind, or a
/// TEXT SQL/bind contains U+0000.
pub fn stamp_adapter_execute_with(
    request: ExecuteRequest,
    catalog: &StampCatalog,
) -> Result<AdapterExecuteRequest, DbErr> {
    let canonical = bookclerk_plugin_abi::UnresolvedExecuteRequest::new(request).canonicalize();
    for stmt in &canonical.request.statements {
        require_portable_text(&stmt.sql).map_err(|err| DbErr::Custom(err.to_string()))?;
        require_portable_text_binds(&stmt.parameters)
            .map_err(|err| DbErr::Custom(err.to_string()))?;
    }
    let proofs = stamp_host_proofs_with(&canonical.request, catalog)?;
    canonical
        .bind_proofs(proofs)
        .map_err(|err| DbErr::Custom(err.to_string()))
}

/// Stamp leftover SQL as a one-statement [`AdapterExecuteRequest`].
///
/// # Errors
///
/// Returns [`DbErr::Custom`] when bind conversion or typecheck fails.
fn leftover_adapter_request(
    sql: &str,
    values: impl IntoIterator<Item = SeaValue>,
    type_env: &SqlTypeEnv,
    kind: DbPlanStatementKind,
    selection: DbResultSelection,
    max_rows: u32,
) -> Result<AdapterExecuteRequest, DbErr> {
    let values: Vec<SeaValue> = values.into_iter().collect();
    let parameters = values
        .iter()
        .map(db_value_from_sea)
        .collect::<Result<Vec<_>, _>>()
        .map_err(DbErr::Custom)?;
    let req = ExecuteRequest {
        operation_id: "leftover-sql".into(),
        request_hash: String::new(),
        deadline_unix_ms: 0,
        statements: vec![TypedDbStatement {
            sql: sql.to_string(),
            parameters,
            kind,
            max_rows,
            result_selection: selection,
            parameter_sets: Vec::new(),
        }],
    };
    stamp_adapter_execute(req, type_env)
}

/// Canonical SQL and SeaORM binds from a leftover stamped envelope.
///
/// # Errors
///
/// Returns [`DbErr::Custom`] when the envelope has no statements.
fn leftover_stamped_sql(envelope: &AdapterExecuteRequest) -> Result<(&str, Vec<SeaValue>), DbErr> {
    let stmt =
        envelope.request.statements.first().ok_or_else(|| {
            DbErr::Custom("leftover AdapterExecuteRequest has no statements".into())
        })?;
    Ok((
        stmt.sql.as_str(),
        stmt.parameters.iter().map(db_value_to_sea).collect(),
    ))
}

/// Stamp leftover canonical SQL, then execute it with sqlite-shaped transport.
///
/// Production leftover goes through SeaORM `execute_raw` on the sqlite-shaped
/// proxy, which stamps with [`bookclerk_plugin_abi::CanonicalExecuteRequest::from_desugared`]
/// (no second desugar). Host leftover must therefore desugar `ORDER BY NULLS`
/// / `NULLIF` **before** transport. Does not start a nested transaction.
///
/// # Errors
///
/// Returns when typecheck fails or the connection rejects the statement.
pub async fn execute_canonical_stamped<C>(
    conn: &C,
    sql: &str,
    values: impl IntoIterator<Item = SeaValue>,
    type_env: &SqlTypeEnv,
) -> Result<u64, DbErr>
where
    C: ConnectionTrait + StreamTrait,
{
    let envelope = leftover_adapter_request(
        sql,
        values,
        type_env,
        DbPlanStatementKind::Execute,
        DbResultSelection::AffectedRows,
        0,
    )?;
    let (sql, values) = leftover_stamped_sql(&envelope)?;
    let res = crate::execute_canonical(conn, sql, values).await?;
    Ok(res.rows_affected())
}

/// Stamp leftover canonical SQL, then query it with sqlite-shaped transport.
///
/// Same desugar-before-transport rule as [`execute_canonical_stamped`]. Does
/// not start a nested transaction.
///
/// # Errors
///
/// Returns when typecheck fails or the connection rejects the statement.
pub async fn query_canonical_stamped<C>(
    conn: &C,
    sql: &str,
    values: impl IntoIterator<Item = SeaValue>,
    type_env: &SqlTypeEnv,
) -> Result<Vec<QueryResult>, DbErr>
where
    C: ConnectionTrait + StreamTrait,
{
    let envelope = leftover_adapter_request(
        sql,
        values,
        type_env,
        DbPlanStatementKind::Select,
        DbResultSelection::Rows,
        0,
    )?;
    let (sql, values) = leftover_stamped_sql(&envelope)?;
    crate::query_canonical(conn, sql, values).await
}

/// Host plans may include already-lowered schema companions (`PRAGMA`,
/// `CREATE FUNCTION`, …) and greenfield DDL. Those get a hash-bound empty
/// proof. Canonical DML is typed against the merged schema in statement order.
///
/// # Errors
///
/// Returns [`DbErr::Custom`] when typecheck fails or a statement yields no proof.
pub fn proofs_for_host_plan(
    req: &ExecuteRequest,
    env: &SqlTypeEnv,
) -> Result<Vec<ResolvedStatement>, DbErr> {
    // Most requests hold no DDL, so the environment is only copied once a
    // statement changes it.
    let mut working = std::borrow::Cow::Borrowed(env);
    let mut proofs = Vec::with_capacity(req.statements.len());
    for stmt in &req.statements {
        let sql = stmt.sql.trim();
        if host_adapter_private_sql(sql) || bookclerk_plugin_abi::statement_is_ddl(sql) {
            apply_schema_sql_to_env(working.to_mut(), sql);
            proofs.push(ResolvedStatement::bound_empty(sql));
            continue;
        }
        let one = ExecuteRequest {
            operation_id: req.operation_id.clone(),
            request_hash: req.request_hash.clone(),
            deadline_unix_ms: req.deadline_unix_ms,
            statements: vec![stmt.clone()],
        };
        let mut typed = typecheck_execute_request_proofs(&one, &working)
            .map_err(|err| DbErr::Custom(err.to_string()))?;
        proofs.push(typed.pop().ok_or_else(|| {
            DbErr::Custom("host SQL typecheck returned no proof for a statement".into())
        })?);
    }
    Ok(proofs)
}

fn host_adapter_private_sql(sql: &str) -> bool {
    let t = sql.trim();
    let u = t.to_ascii_uppercase();
    crate::is_host_schema_version_marker(t)
        || serialization_slot_sql(&u)
        || u.starts_with("PRAGMA ")
        || u.contains(" FROM PRAGMA_")
        || u.starts_with("SET LOCAL ")
        || u.starts_with("CREATE OR REPLACE FUNCTION")
        || u.starts_with("CREATE FUNCTION")
        || u.starts_with("CREATE TRIGGER")
        || u.starts_with("DROP FUNCTION")
        || u.starts_with("DROP TRIGGER")
        || u.starts_with("ALTER TABLE")
        || u.starts_with("DO $")
}

/// Host-authored `schema:{namespace}` fencing DML (not guest SQL).
fn serialization_slot_sql(upper: &str) -> bool {
    (upper.starts_with("INSERT ") || upper.starts_with("UPDATE "))
        && upper.contains("BOOKCLERK_SLOTS")
}

/// The host bookkeeping tables (receipts, pragma views and the binding
/// catalog companions), parsed once per process: they come from fixed
/// statements.
fn bookkeeping_type_env() -> &'static SqlTypeEnv {
    static ENV: std::sync::OnceLock<SqlTypeEnv> = std::sync::OnceLock::new();
    ENV.get_or_init(|| {
        let mut env = sql_host_bookkeeping_type_env();
        apply_schema_sql_to_env(&mut env, &sql_catalog_create_table_sql());
        apply_schema_sql_to_env(&mut env, &sql_schema_create_table_sql());
        apply_schema_sql_to_env(&mut env, &sql_ddl_create_table_sql());
        env
    })
}

/// `catalog` merged over [`bookkeeping_type_env`].
fn type_env_with_bookkeeping(catalog: &SqlTypeEnv) -> SqlTypeEnv {
    let mut env = bookkeeping_type_env().clone();
    env.merge(catalog);
    env
}

/// # Errors
///
/// Returns [`DbErr`] when the physical table is missing, is an uncatalogued
/// orphan, or does not match the catalog fingerprint.
async fn reconcile_physical(
    txn: &impl ConnectionTrait,
    backend: sea_orm::DatabaseBackend,
    action: &SchemaAction,
    env: &SqlTypeEnv,
) -> Result<(), DbErr> {
    match action {
        SchemaAction::Create {
            schema,
            fingerprint,
            noop,
        } => {
            let table = schema.table.as_str();
            let exists = physical_table_exists(txn, backend, table).await?;
            if *noop {
                if !exists {
                    return Err(DbErr::Custom(format!(
                        "binding catalog lists table {table} but the physical table is missing"
                    )));
                }
            } else if exists {
                return Err(DbErr::Custom(format!(
                    "physical table {table} exists without catalog metadata; refusing to adopt it"
                )));
            }
            if exists {
                if let Some(physical) = physical_table_fingerprint(txn, backend, table).await? {
                    if physical != *fingerprint {
                        return Err(DbErr::Custom(format!(
                            "catalog fingerprint for {table} does not match the physical schema"
                        )));
                    }
                } else if let Some(physical_cols) =
                    physical_table_columns(txn, backend, table).await?
                {
                    let Some(catalog_cols) = env.table_columns(table) else {
                        return Err(DbErr::Custom(format!(
                            "catalog fingerprint for {table} cannot be compared to the physical schema"
                        )));
                    };
                    if !physical_columns_match(catalog_cols, &physical_cols) {
                        return Err(DbErr::Custom(format!(
                            "catalog fingerprint for {table} does not match the physical schema"
                        )));
                    }
                }
            }
            Ok(())
        }
        SchemaAction::Drop { table } => {
            let _ = table;
            Ok(())
        }
        SchemaAction::None => Ok(()),
    }
}

fn physical_columns_match(catalog: &[(String, SqlType)], physical: &[(String, SqlType)]) -> bool {
    catalog.len() == physical.len()
        && catalog
            .iter()
            .zip(physical.iter())
            .all(|((a, ta), (b, tb))| a == b && ta == tb)
}

/// # Errors
///
/// Returns [`DbErr`] when the existence probe query fails.
async fn physical_table_exists(
    txn: &impl ConnectionTrait,
    backend: sea_orm::DatabaseBackend,
    table: &str,
) -> Result<bool, DbErr> {
    let sql = if backend == sea_orm::DatabaseBackend::Postgres {
        format!(
            "SELECT 1 FROM pg_catalog.pg_class c \
             JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
             WHERE n.nspname = current_schema() AND c.relkind IN ('r', 'p') \
             AND c.relname = {}",
            sql_string_literal(&table.to_ascii_lowercase())
        )
    } else {
        format!(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = {}",
            sql_string_literal(table)
        )
    };
    let rows = txn
        .query_all_raw(Statement::from_string(backend, sql))
        .await?;
    Ok(!rows.is_empty())
}

/// # Errors
///
/// Returns [`DbErr`] when `sqlite_master` cannot be queried.
async fn physical_table_fingerprint(
    txn: &impl ConnectionTrait,
    backend: sea_orm::DatabaseBackend,
    table: &str,
) -> Result<Option<String>, DbErr> {
    if backend == sea_orm::DatabaseBackend::Postgres {
        return Ok(None);
    }
    let sql = format!(
        "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = {}",
        sql_string_literal(table)
    );
    let rows = txn
        .query_all_raw(Statement::from_string(backend, sql))
        .await?;
    let Some(row) = rows.first() else {
        return Ok(None);
    };
    let ddl = query_result_text(row, "sql");
    Ok(parse_create_table_schema(&ddl).map(|s| s.fingerprint()))
}

/// # Errors
///
/// Returns [`DbErr`] when the PostgreSQL attribute catalog cannot be queried.
async fn physical_table_columns(
    txn: &impl ConnectionTrait,
    backend: sea_orm::DatabaseBackend,
    table: &str,
) -> Result<Option<Vec<(String, SqlType)>>, DbErr> {
    if backend != sea_orm::DatabaseBackend::Postgres {
        return Ok(None);
    }
    let sql = format!(
        "SELECT a.attname::text AS column_name, t.typname::text AS data_type \
         FROM pg_catalog.pg_attribute a \
         JOIN pg_catalog.pg_class c ON c.oid = a.attrelid \
         JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace \
         JOIN pg_catalog.pg_type t ON t.oid = a.atttypid \
         WHERE n.nspname = current_schema() AND c.relkind IN ('r', 'p') \
         AND c.relname = {} AND a.attnum > 0 AND NOT a.attisdropped \
         ORDER BY a.attnum",
        sql_string_literal(&table.to_ascii_lowercase())
    );
    let rows = txn
        .query_all_raw(Statement::from_string(backend, sql))
        .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    let mut cols = Vec::with_capacity(rows.len());
    for row in rows {
        let name = query_result_text(&row, "column_name").to_ascii_lowercase();
        let ty_name = query_result_text(&row, "data_type");
        let Some(ty) = postgres_typname_to_sql_type(&ty_name) else {
            return Err(DbErr::Custom(format!(
                "physical column {table}.{name} has non-v1 type {ty_name}"
            )));
        };
        cols.push((name, ty));
    }
    Ok(Some(cols))
}

fn postgres_typname_to_sql_type(ty: &str) -> Option<SqlType> {
    match ty.to_ascii_lowercase().as_str() {
        "int2" | "int4" | "int8" | "integer" | "bigint" | "smallint" => Some(SqlType::Integer),
        "float4" | "float8" | "real" | "double precision" => Some(SqlType::Real),
        "text" | "varchar" | "bpchar" | "name" => Some(SqlType::Text),
        "bytea" => Some(SqlType::Blob),
        "bool" | "boolean" => Some(SqlType::Boolean),
        _ => SqlType::from_column_ident(ty),
    }
}

/// Reads a TEXT catalog cell by column name (ProxyRow maps are not SELECT-ordered).
fn query_result_text(row: &QueryResult, column: &str) -> String {
    row.try_get::<String>("", column)
        .or_else(|_| {
            row.try_get::<Option<String>>("", column)
                .map(|s| s.unwrap_or_default())
        })
        .or_else(|_| row.try_get::<String>(SQL_CATALOG_TABLE, column))
        .or_else(|_| {
            row.try_get::<Option<String>>(SQL_CATALOG_TABLE, column)
                .map(|s| s.unwrap_or_default())
        })
        .unwrap_or_default()
}

/// Applies a statement's schema action to a possibly shared environment,
/// copying it only when the action changes it.
///
/// A remembered snapshot shares its `Arc` with the process memo, so asking for
/// mutable access unconditionally would deep-copy the whole catalog for every
/// plain `SELECT`. This mirrors [`apply_schema_action_to_env`]'s no-op cases.
///
/// # Arguments
///
/// * `env` - The batch's environment, possibly shared with the memo.
/// * `action` - The statement's resolved schema action.
fn apply_schema_action_to_shared_env(env: &mut Arc<SqlTypeEnv>, action: &SchemaAction) {
    let changes = match action {
        SchemaAction::Create { schema, noop, .. } => !*noop && !env.has_table(&schema.table),
        SchemaAction::Drop { .. } => true,
        SchemaAction::None => false,
    };
    if changes {
        apply_schema_action_to_env(Arc::make_mut(env), action);
    }
}

/// Reports whether a canonical statement could change the type environment.
///
/// Only `CREATE`, `DROP` and `ALTER` statements reach the environment through
/// [`apply_schema_sql_to_env`]; anything else leaves it alone, so a shared
/// snapshot need not be copied for it.
///
/// # Arguments
///
/// * `sql` - The canonical statement text.
///
/// # Returns
///
/// `true` when the statement starts with one of those keywords.
fn may_change_schema(sql: &str) -> bool {
    let word = sql
        .trim_start()
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or("");
    ["CREATE", "DROP", "ALTER"]
        .iter()
        .any(|kw| word.eq_ignore_ascii_case(kw))
}

/// Reads a boolean cell by column name; a missing, `NULL` or non-boolean
/// cell reads as false.
fn query_result_bool(row: &QueryResult, column: &str) -> bool {
    row.try_get::<bool>("", column)
        .ok()
        .or_else(|| row.try_get::<Option<bool>>("", column).ok().flatten())
        .unwrap_or(false)
}

/// Reads an integer cell by column name, accepting 32- and 64-bit values.
fn query_result_i64(row: &QueryResult, column: &str) -> Option<i64> {
    row.try_get::<i64>("", column)
        .ok()
        .or_else(|| row.try_get::<i32>("", column).ok().map(i64::from))
        .or_else(|| row.try_get::<Option<i64>>("", column).ok().flatten())
        .or_else(|| {
            row.try_get::<Option<i32>>("", column)
                .ok()
                .flatten()
                .map(i64::from)
        })
}

/// Convert a typed bind into a SeaORM value without JSON / `b64:` decoding.
#[must_use]
pub fn db_value_to_sea(value: &DbValue) -> SeaValue {
    match value {
        DbValue::Null(DbType::Unspecified | DbType::Text) => SeaValue::String(None),
        DbValue::Null(DbType::Int64) => SeaValue::BigInt(None),
        DbValue::Null(DbType::Float64) => SeaValue::Double(None),
        DbValue::Null(DbType::Bytes) => SeaValue::Bytes(None),
        DbValue::Null(DbType::Bool) => SeaValue::Bool(None),
        DbValue::Text(s) => SeaValue::String(Some(s.clone())),
        DbValue::Int64(n) => SeaValue::BigInt(Some(*n)),
        DbValue::Float64(n) => SeaValue::Double(Some(*n)),
        DbValue::Bytes(b) => SeaValue::Bytes(Some(b.clone())),
        DbValue::Boolean(b) => SeaValue::Bool(Some(*b)),
    }
}

/// Reconstruct a typed cell from a SeaORM value.
///
/// Unlike the JSON guest path, this preserves engine types: a BLOB column
/// becomes [`DbValue::Bytes`], and `b64:` text is left as [`DbValue::Text`].
///
/// # Errors
///
/// Returns when the SeaORM value is outside the universal domain, or TEXT
/// contains U+0000.
pub fn db_value_from_sea(v: &SeaValue) -> Result<DbValue, String> {
    match v {
        SeaValue::Bool(Some(b)) => Ok(DbValue::Boolean(*b)),
        SeaValue::TinyInt(Some(n)) => Ok(DbValue::Int64(i64::from(*n))),
        SeaValue::SmallInt(Some(n)) => Ok(DbValue::Int64(i64::from(*n))),
        SeaValue::Int(Some(n)) => Ok(DbValue::Int64(i64::from(*n))),
        SeaValue::BigInt(Some(n)) => Ok(DbValue::Int64(*n)),
        SeaValue::TinyUnsigned(Some(n)) => Ok(DbValue::Int64(i64::from(*n))),
        SeaValue::SmallUnsigned(Some(n)) => Ok(DbValue::Int64(i64::from(*n))),
        SeaValue::Unsigned(Some(n)) => Ok(DbValue::Int64(i64::from(*n))),
        SeaValue::BigUnsigned(Some(n)) => i64::try_from(*n)
            .map(DbValue::Int64)
            .map_err(|_| format!("unsigned integer {n} overflows int64")),
        SeaValue::Float(Some(n)) => {
            let f = f64::from(*n);
            if !f.is_finite() {
                return Err("float64 value is not finite".into());
            }
            Ok(DbValue::Float64(f))
        }
        SeaValue::Double(Some(n)) => {
            if !n.is_finite() {
                return Err("float64 value is not finite".into());
            }
            Ok(DbValue::Float64(*n))
        }
        SeaValue::String(Some(s)) => {
            require_portable_text(s).map_err(|err| err.to_string())?;
            Ok(DbValue::Text(s.to_string()))
        }
        SeaValue::Char(Some(c)) => {
            let s = c.to_string();
            require_portable_text(&s).map_err(|err| err.to_string())?;
            Ok(DbValue::Text(s))
        }
        SeaValue::Bytes(Some(b)) => Ok(DbValue::Bytes(b.to_vec())),
        SeaValue::ChronoDateTimeUtc(Some(dt)) => Ok(DbValue::Text(dt.to_rfc3339())),
        SeaValue::ChronoDateTime(Some(dt)) => Ok(DbValue::Text(dt.and_utc().to_rfc3339())),
        SeaValue::ChronoDate(Some(d)) => Ok(DbValue::Text(d.to_string())),
        SeaValue::ChronoTime(Some(t)) => Ok(DbValue::Text(t.to_string())),
        SeaValue::ChronoDateTimeWithTimeZone(Some(dt)) => Ok(DbValue::Text(dt.to_rfc3339())),
        SeaValue::ChronoDateTimeLocal(Some(dt)) => Ok(DbValue::Text(dt.to_rfc3339())),
        SeaValue::Uuid(Some(u)) => Ok(DbValue::Text(u.to_string())),
        SeaValue::Json(Some(_)) => Err("json is not a baseline DbValue".into()),
        SeaValue::Enum(_) => Err("enums are not a baseline DbValue".into()),
        SeaValue::Array(_, _) => Err("arrays are not a baseline DbValue".into()),
        SeaValue::Bool(None) => Ok(DbValue::Null(DbType::Bool)),
        SeaValue::TinyInt(None)
        | SeaValue::SmallInt(None)
        | SeaValue::Int(None)
        | SeaValue::BigInt(None)
        | SeaValue::TinyUnsigned(None)
        | SeaValue::SmallUnsigned(None)
        | SeaValue::Unsigned(None)
        | SeaValue::BigUnsigned(None) => Ok(DbValue::Null(DbType::Int64)),
        SeaValue::Float(None) | SeaValue::Double(None) => Ok(DbValue::Null(DbType::Float64)),
        SeaValue::Bytes(None) => Ok(DbValue::Null(DbType::Bytes)),
        SeaValue::String(None)
        | SeaValue::Char(None)
        | SeaValue::ChronoDateTimeUtc(None)
        | SeaValue::ChronoDateTime(None)
        | SeaValue::ChronoDate(None)
        | SeaValue::ChronoTime(None)
        | SeaValue::ChronoDateTimeWithTimeZone(None)
        | SeaValue::ChronoDateTimeLocal(None)
        | SeaValue::Json(None)
        | SeaValue::Uuid(None) => Ok(DbValue::Null(DbType::Text)),
    }
}

/// `DbType` of a non-null cell (typed nulls keep their declared type).
fn db_type_of(v: &DbValue) -> DbType {
    match v {
        DbValue::Null(ty) => *ty,
        DbValue::Boolean(_) => DbType::Bool,
        DbValue::Int64(_) => DbType::Int64,
        DbValue::Float64(_) => DbType::Float64,
        DbValue::Text(_) => DbType::Text,
        DbValue::Bytes(_) => DbType::Bytes,
    }
}

/// UTF-8 / blob byte length of a cell (0 for scalars).
fn db_value_cell_len(v: &DbValue) -> usize {
    match v {
        DbValue::Text(s) => s.len(),
        DbValue::Bytes(b) => b.len(),
        _ => 0,
    }
}

/// Builds a positional [`StatementResult`] from engine [`QueryResult`]s.
///
/// Column names and declared types come from rusqlite/SQLite metadata when the
/// adapter recorded them ([`take_positional_result_columns`]), otherwise from
/// the first engine row (Postgres `type_info`, else `column_names`). Postgres
/// `?column?` labels are uniquified when two unnamed items would otherwise
/// collide. Guest duplicate aliases are rejected here, before any name-keyed
/// map conversion. Empty Postgres `SELECT`s record metadata via a one-row
/// probe first.
///
/// # Errors
///
/// Returns when a row exceeds the result cap, a cell exceeds `max_cell_bytes`,
/// the encoded statement exceeds `max_result_bytes`, a SeaORM value is outside
/// the universal domain, or column names are duplicated.
///
/// # Returns
///
/// The statement result and its Cap'n-encoded size in bytes, which the
/// caller charges against the whole-batch budget.
fn statement_result_from_query_results(
    engine_rows: &[QueryResult],
    kind: DbPlanStatementKind,
    caps: ExecCaps,
    row_cap: u32,
) -> Result<(StatementResult, usize), DbErr> {
    if exceeds_result_row_cap(engine_rows.len(), row_cap) {
        let used = u64::try_from(engine_rows.len()).unwrap_or(u64::MAX);
        return Err(DbErr::Custom(
            LimitExceeded::new("maxResultRows", u64::from(row_cap), used).to_message(),
        ));
    }
    let mut db_columns = result_columns_for(engine_rows)?;
    let db_rows = db_rows_from_query_results(engine_rows, &db_columns, caps)?;
    infer_unspecified_column_types(&mut db_columns, &db_rows);
    let mut result = StatementResult::from_rows(db_columns, db_rows).map_err(DbErr::Custom)?;
    result.rows_affected = rows_affected_for_kind(kind, result.rows.len());
    let encoded_len = reject_statement_result_bytes(&result, caps.max_result_bytes)?;
    Ok((result, encoded_len))
}

/// Result columns of a statement whose first rows are `engine_rows`: the
/// metadata the engine recorded for it, else the names and types of the
/// first row, with Postgres' anonymous columns made unique.
///
/// # Errors
///
/// Returns when two columns share a name.
fn result_columns_for(engine_rows: &[QueryResult]) -> Result<Vec<DbColumn>, DbErr> {
    let mut db_columns = take_positional_result_columns().unwrap_or_else(|| {
        engine_rows
            .first()
            .map(db_columns_from_engine_row)
            .unwrap_or_default()
    });
    uniquify_postgres_anonymous_columns(&mut db_columns);
    reject_duplicate_column_names(&db_columns)?;
    Ok(db_columns)
}

/// Converts engine rows to wire rows under `db_columns`, holding each cell
/// to `caps.max_cell_bytes`.
///
/// # Errors
///
/// Returns when a cell cannot be read as its column's type or is larger
/// than `maxCellBytes`.
fn db_rows_from_query_results(
    engine_rows: &[QueryResult],
    db_columns: &[DbColumn],
    caps: ExecCaps,
) -> Result<Vec<DbRow>, DbErr> {
    let mut db_rows = Vec::with_capacity(engine_rows.len());
    for engine in engine_rows {
        let values = db_values_from_query_result(engine, db_columns)?;
        if caps.max_cell_bytes > 0 {
            let cap = usize::try_from(caps.max_cell_bytes).unwrap_or(usize::MAX);
            for (col, cell) in db_columns.iter().zip(values.iter()) {
                let n = db_value_cell_len(cell);
                if n > cap {
                    let used = u64::try_from(n).unwrap_or(u64::MAX);
                    return Err(DbErr::Custom(format!(
                        "{} (column `{}`)",
                        LimitExceeded::new("maxCellBytes", u64::from(caps.max_cell_bytes), used)
                            .to_message(),
                        col.name
                    )));
                }
            }
        }
        db_rows.push(DbRow { values });
    }
    Ok(db_rows)
}

/// Gives each column still typed `Unspecified` the type of its first
/// non-NULL cell in `db_rows`, else the type its first row's NULL carries.
fn infer_unspecified_column_types(db_columns: &mut [DbColumn], db_rows: &[DbRow]) {
    infer_unspecified_column_types_from_values(db_columns, db_rows);
    for (i, col) in db_columns.iter_mut().enumerate() {
        if col.db_type == DbType::Unspecified {
            if let Some(DbValue::Null(ty)) = db_rows.first().and_then(|r| r.values.get(i)) {
                col.db_type = *ty;
            }
        }
    }
}

/// Fills in `Unspecified` column types from the first non-NULL cell of each
/// column in `db_rows`, leaving a column with only NULL cells `Unspecified`
/// (the first page of a streamed read: later pages may still carry a
/// value, and a NULL's engine tag is only a fallback).
fn infer_unspecified_column_types_from_values(db_columns: &mut [DbColumn], db_rows: &[DbRow]) {
    for (i, col) in db_columns.iter_mut().enumerate() {
        if col.db_type != DbType::Unspecified {
            continue;
        }
        for row in db_rows {
            if let Some(cell) = row.values.get(i) {
                if !matches!(cell, DbValue::Null(_)) {
                    col.db_type = db_type_of(cell);
                    break;
                }
            }
        }
    }
}

/// Engine rows a streaming read converts and sends at once, at most.
const STREAM_PAGE_ROWS: usize = 64;

/// Encoded bytes a streaming read gathers before it sends a page; a page
/// becomes about one `Rows` frame.
const STREAM_PAGE_BYTES: usize = 64 * 1024;

/// Runs one row-returning read and sends its rows to `sink` as the engine
/// produces them, a page at a time, instead of collecting the result.
///
/// The `Statement` frame goes out with the first page, so the columns come
/// from the engine's metadata or that page (see [`result_columns_for`]; a
/// column the engine leaves untyped whose first page is all NULL is
/// advertised with the type its NULLs carry, while every cell keeps its own
/// type tag). Every page is converted under the engine's columns, as the
/// collected path converts its rows. The statement is held to `row_cap` and
/// `caps.max_result_bytes` as it streams: a page that would pass either is
/// refused before it is sent, which a reader sees as the stream's error
/// after the pages that fit.
///
/// # Returns
///
/// The statement's columns with no rows, and the encoded bytes it sent for
/// the batch budget.
///
/// # Errors
///
/// Returns the engine's error, a limit error, or `cancelled` once the
/// sink's reader has gone away.
#[allow(clippy::too_many_arguments)]
async fn stream_query_statement<C>(
    conn: &C,
    backend: sea_orm::DatabaseBackend,
    sea_stmt: Statement,
    sql: &str,
    params: &[DbValue],
    wrap_limit: bool,
    caps: ExecCaps,
    row_cap: u32,
    index: u32,
    sink: &bookclerk_plugin_abi::ExecuteStreamWriter,
    deadline_unix_ms: Option<u64>,
) -> Result<(StatementResult, usize), DbErr>
where
    C: ConnectionTrait + StreamTrait,
{
    let to_db = |err: bookclerk_plugin_abi::PluginError| DbErr::Custom(err.to_string());
    let mut source = Some(RowSource::open(conn, backend, sea_stmt).await?);
    let mut page: Vec<QueryResult> = Vec::new();
    let mut page_bytes = 0usize;
    // The columns as the engine reports them, which every page converts
    // under (as the collected path converts all its rows), and the columns
    // sent, whose `Unspecified` types the first page filled in.
    let mut columns: Option<(Vec<DbColumn>, Vec<DbColumn>)> = None;
    let mut seen = 0usize;
    let mut sent = 0usize;
    // The statement's encoded envelope (its columns), charged ahead of the
    // rows so each page is checked against what the final admission counts.
    let mut reserved = 0usize;
    // Encodes `rows` and refuses them before they leave when they would take
    // the statement past `maxResultBytes`, so no row past the cap is sent.
    let checked = |rows: &[DbRow], sent: usize| {
        let encoded =
            bookclerk_plugin_abi::ExecuteStreamWriter::encode_rows(rows).map_err(to_db)?;
        reject_streamed_bytes(
            sent.saturating_add(add_sent(encoded.bytes())),
            caps.max_result_bytes,
        )?;
        Ok::<_, DbErr>(encoded)
    };
    while let Some(rows) = source.as_mut() {
        let next = tokio::select! {
            row = rows.next() => row?,
            () = sink.closed() => return Err(to_db(bookclerk_plugin_abi::PluginError::cancelled(
                "the streamed reply's reader went away",
            ))),
            () = deadline_passes(deadline_unix_ms) => return Err(stream_deadline_err()),
        };
        let end = next.is_none();
        if end {
            // A PostgreSQL cursor holds the transaction's connection until
            // it is dropped, and the empty-result probe below needs it.
            source = None;
        }
        if let Some(row) = next {
            // A SQLite proxy row was charged to the request's row budget
            // where the proxy read it; only an engine row (PostgreSQL) is
            // charged here, so no row counts twice.
            if row.try_as_proxy_row().is_none() {
                let _ = crate::note_query_row();
            }
            seen = seen.saturating_add(1);
            if exceeds_result_row_cap(seen, row_cap) {
                let used = u64::try_from(seen).unwrap_or(u64::MAX);
                return Err(DbErr::Custom(
                    LimitExceeded::new("maxResultRows", u64::from(row_cap), used).to_message(),
                ));
            }
            page_bytes = page_bytes.saturating_add(crate::exec::row_payload_len(&row));
            page.push(row);
        }
        let flush = page.len() >= STREAM_PAGE_ROWS
            || page_bytes >= STREAM_PAGE_BYTES
            || (end && (columns.is_none() || !page.is_empty()));
        if flush {
            let (raw, cols) = match columns.take() {
                Some(cols) => cols,
                None => {
                    if page.is_empty()
                        && backend == sea_orm::DatabaseBackend::Postgres
                        && wrap_limit
                    {
                        record_postgres_empty_result_columns(conn, sql, params).await?;
                    }
                    let raw = result_columns_for(&page)?;
                    let rows = db_rows_from_query_results(&page, &raw, caps)?;
                    let mut cols = raw.clone();
                    if end {
                        // The whole result: typed as the collected path types it.
                        infer_unspecified_column_types(&mut cols, &rows);
                    } else {
                        // More pages follow, so a column with only NULLs
                        // so far stays `Unspecified` rather than taking the
                        // engine's NULL tag.
                        infer_unspecified_column_types_from_values(&mut cols, &rows);
                    }
                    // Checked here, as `StatementResult::from_rows` would.
                    let envelope = StatementResult::from_rows(cols.clone(), Vec::new())
                        .map_err(DbErr::Custom)?;
                    reserved = reject_statement_result_bytes(&envelope, 0)?;
                    let encoded = checked(&rows, reserved.saturating_add(sent))?;
                    within_deadline(deadline_unix_ms, sink.statement(index, &cols, 0))
                        .await?
                        .map_err(to_db)?;
                    let rows_sent = within_deadline(deadline_unix_ms, sink.send_rows(encoded))
                        .await?
                        .map_err(to_db)?;
                    sent = sent.saturating_add(add_sent(rows_sent));
                    page.clear();
                    page_bytes = 0;
                    columns = Some((raw, cols));
                    if end {
                        break;
                    }
                    continue;
                }
            };
            let rows = db_rows_from_query_results(&page, &raw, caps)?;
            let encoded = checked(&rows, reserved.saturating_add(sent))?;
            let rows_sent = within_deadline(deadline_unix_ms, sink.send_rows(encoded))
                .await?
                .map_err(to_db)?;
            sent = sent.saturating_add(add_sent(rows_sent));
            page.clear();
            page_bytes = 0;
            columns = Some((raw, cols));
        }
        if end {
            break;
        }
    }
    let result = StatementResult {
        rows: Vec::new(),
        columns: columns.map(|(_, cols)| cols).unwrap_or_default(),
        rows_affected: 0,
    };
    let envelope = reject_statement_result_bytes(&result, 0)?;
    Ok((result, envelope.saturating_add(sent)))
}

/// Resolves once `deadline_unix_ms` has passed; never without one.
async fn deadline_passes(deadline_unix_ms: Option<u64>) {
    match crate::exec::remaining_deadline_ms(deadline_unix_ms) {
        Some(ms) => tokio::time::sleep(std::time::Duration::from_millis(ms)).await,
        None => std::future::pending().await,
    }
}

/// The error a streamed read ends with at its deadline, so it rolls back
/// itself (keeping its connection and lane until then) rather than being
/// dropped mid-transaction.
fn stream_deadline_err() -> DbErr {
    DbErr::Custom("deadline_exceeded: the streamed read did not finish before its deadline".into())
}

/// Runs `fut` (a send to a reader that may have stopped reading) unless the
/// deadline passes first.
///
/// # Errors
///
/// [`stream_deadline_err`] at the deadline; otherwise `fut`'s own result,
/// nested.
async fn within_deadline<T>(
    deadline_unix_ms: Option<u64>,
    fut: impl std::future::Future<Output = T>,
) -> Result<T, DbErr> {
    tokio::select! {
        out = fut => Ok(out),
        () = deadline_passes(deadline_unix_ms) => Err(stream_deadline_err()),
    }
}

/// Rows of one streamed query as the engine produces them.
enum RowSource<'a> {
    /// A driver that streams rows itself (PostgreSQL through sqlx).
    Engine(futures::stream::BoxStream<'a, Result<QueryResult, DbErr>>),
    /// An engine proxy (SQLite) that sends pages through the request
    /// budget's page sink ([`ExecBudget::set_row_pages`]) while its query
    /// runs; a proxy that does not stream returns its rows from the query.
    Pages {
        /// Pages the proxy sent.
        pages: tokio::sync::mpsc::Receiver<Vec<sea_orm::ProxyRow>>,
        /// The query, until it returns.
        query: Option<futures::future::BoxFuture<'a, Result<Vec<QueryResult>, DbErr>>>,
        /// The request budget holding the page sink.
        budget: Option<Arc<ExecBudget>>,
        /// Rows received and not handed out yet.
        ready: std::collections::VecDeque<QueryResult>,
        /// Rows the query returned itself (a proxy that did not stream),
        /// handed out after every page.
        returned: Vec<QueryResult>,
    },
}

/// Pages an engine proxy may have sent that the streamed read has not taken
/// yet; past it the proxy waits.
const STREAM_PROXY_PAGES: usize = 2;

impl<'a> RowSource<'a> {
    /// Starts `sea_stmt` on `conn`.
    ///
    /// # Errors
    ///
    /// The engine's error when the query cannot start.
    async fn open<C>(
        conn: &'a C,
        backend: sea_orm::DatabaseBackend,
        sea_stmt: Statement,
    ) -> Result<Self, DbErr>
    where
        C: ConnectionTrait + StreamTrait,
    {
        if backend == sea_orm::DatabaseBackend::Postgres {
            let stream = conn.stream_raw(sea_stmt).await?;
            return Ok(Self::Engine(Box::pin(stream)));
        }
        let (tx, rx) = tokio::sync::mpsc::channel(STREAM_PROXY_PAGES);
        let budget = crate::proxy_txn::current_exec_budget();
        if let Some(budget) = budget.as_ref() {
            budget.set_row_pages(tx);
        }
        Ok(Self::Pages {
            pages: rx,
            query: Some(Box::pin(conn.query_all_raw(sea_stmt))),
            budget,
            ready: std::collections::VecDeque::new(),
            returned: Vec::new(),
        })
    }

    /// The next row, or `None` after the last.
    ///
    /// # Errors
    ///
    /// The engine's error.
    async fn next(&mut self) -> Result<Option<QueryResult>, DbErr> {
        match self {
            Self::Engine(stream) => stream.try_next().await,
            Self::Pages {
                pages,
                query,
                budget,
                ready,
                returned,
            } => loop {
                if let Some(row) = ready.pop_front() {
                    return Ok(Some(row));
                }
                if let Some(running) = query.as_mut() {
                    tokio::select! {
                        biased;
                        page = pages.recv() => {
                            if let Some(page) = page {
                                ready.extend(page.into_iter().map(QueryResult::from));
                                continue;
                            }
                            // Every sender is gone, so the proxy has sent its
                            // last page: only the query's own return is left.
                            budget.take();
                            if let Some(rest) = query.take() {
                                *returned = rest.await?;
                            }
                        }
                        done = running => {
                            *query = None;
                            // A proxy that did not take the sink leaves it in
                            // the budget; dropping it ends the page channel.
                            if let Some(budget) = budget.take() {
                                drop(budget.take_row_pages());
                            }
                            *returned = done?;
                        }
                    }
                    continue;
                }
                if let Some(page) = pages.recv().await {
                    ready.extend(page.into_iter().map(QueryResult::from));
                    continue;
                }
                if returned.is_empty() {
                    return Ok(None);
                }
                ready.extend(std::mem::take(returned));
            },
        }
    }
}

/// Encoded bytes a send reported, as `usize`.
fn add_sent(bytes: u64) -> usize {
    usize::try_from(bytes).unwrap_or(usize::MAX)
}

/// Fails once a streaming statement has sent more than `max_result_bytes`
/// (`0` = unlimited).
///
/// # Errors
///
/// A `maxResultBytes` limit error, which [`BatchByteBudget::rewrite`]
/// renames when the whole-batch budget is the one that binds.
fn reject_streamed_bytes(sent: usize, max_result_bytes: u32) -> Result<(), DbErr> {
    if max_result_bytes == 0 {
        return Ok(());
    }
    let cap = usize::try_from(max_result_bytes).unwrap_or(usize::MAX);
    if sent > cap {
        let used = u64::try_from(sent).unwrap_or(u64::MAX);
        return Err(DbErr::Custom(
            LimitExceeded::new("maxResultBytes", u64::from(max_result_bytes), used).to_message(),
        ));
    }
    Ok(())
}

/// Records column names/types for a Postgres `SELECT` that returned no rows.
///
/// sqlx only materializes `RowDescription` on a `PgRow`, so a `SELECT` with
/// no rows carries no column metadata. The probe asks the **same**
/// connection (and so the same transaction, with its uncommitted schema)
/// for exactly one null-extended row of the statement's columns: the
/// statement sits under `LIMIT 0` on the nullable side of a `LEFT JOIN`
/// against a one-row relation. A zero `LIMIT` never pulls a row from its
/// input, so volatile functions are not evaluated and no row is locked a
/// second time, while the probe's `RowDescription` names and types the
/// statement's own output columns exactly (`?column?` included). No second
/// pooled connection is needed, which is what lets every pooled connection
/// serve a lane.
///
/// # Arguments
///
/// * `conn` - The connection or transaction that ran the statement.
/// * `sql` - The physical statement exactly as it ran.
/// * `parameters` - Its bind values, in order.
///
/// # Errors
///
/// Returns when the engine rejects the probe or answers it without a row.
async fn record_postgres_empty_result_columns<C>(
    conn: &C,
    sql: &str,
    parameters: &[DbValue],
) -> Result<(), DbErr>
where
    C: ConnectionTrait,
{
    let values: Vec<SeaValue> = parameters.iter().map(db_value_to_sea).collect();
    let probe = Statement::from_sql_and_values(
        sea_orm::DatabaseBackend::Postgres,
        postgres_empty_result_probe_sql(sql),
        values,
    );
    let row = conn
        .query_one_raw(probe)
        .await?
        .ok_or_else(|| DbErr::Custom("postgres describe probe answered without a row".into()))?;
    set_positional_result_columns(db_columns_from_engine_row(&row));
    Ok(())
}

/// When `session` asks for it on PostgreSQL, sets `statement_timeout` to
/// the time left before its deadline, so the next statement is cancelled by
/// the server at the deadline rather than a timeout set earlier.
///
/// # Errors
///
/// The engine's error when the setting is refused.
async fn bound_statement_by_deadline<C: ConnectionTrait>(
    txn: &C,
    backend: sea_orm::DatabaseBackend,
    session: &AtomicSession,
) -> Result<(), DbErr> {
    if !session.bound_each_statement || backend != sea_orm::DatabaseBackend::Postgres {
        return Ok(());
    }
    let Some(ms) = remaining_deadline_ms(session.deadline_unix_ms) else {
        return Ok(());
    };
    txn.execute_raw(Statement::from_string(
        backend,
        format!("SET LOCAL statement_timeout = '{}ms'", ms.max(1)),
    ))
    .await
    .map(|_| ())
}

/// The one-row probe [`record_postgres_empty_result_columns`] runs for `sql`.
fn postgres_empty_result_probe_sql(sql: &str) -> String {
    let inner = sql.trim().trim_end_matches(';');
    format!(
        "SELECT _bc_probe.* FROM (SELECT 1) AS _bc_one LEFT JOIN \
         (SELECT * FROM ({inner}\n) AS _bc_described LIMIT 0) AS _bc_probe ON TRUE"
    )
}

/// Positional [`DbColumn`]s from one engine row (Postgres OIDs when present).
fn db_columns_from_engine_row(row: &QueryResult) -> Vec<DbColumn> {
    if let Some(pg) = row.try_as_pg_row() {
        use sea_orm::sqlx::{Column, Row, TypeInfo};
        return pg
            .columns()
            .iter()
            .map(|c| DbColumn {
                name: c.name().to_string(),
                db_type: db_type_from_pg_type_name(c.type_info().name()),
            })
            .collect();
    }
    row.column_names()
        .into_iter()
        .map(|name| DbColumn {
            name,
            db_type: DbType::Unspecified,
        })
        .collect()
}

/// Maps a sqlx Postgres `TypeInfo::name` onto the universal [`DbType`].
fn db_type_from_pg_type_name(name: &str) -> DbType {
    match name {
        "BOOL" => DbType::Bool,
        "INT2" | "INT4" | "INT8" | "SMALLINT" | "INT" | "INTEGER" | "BIGINT" | "SMALLSERIAL"
        | "SERIAL" | "BIGSERIAL" | "OID" => DbType::Int64,
        "FLOAT4" | "FLOAT8" | "REAL" | "DOUBLE PRECISION" => DbType::Float64,
        "BYTEA" => DbType::Bytes,
        "TEXT" | "VARCHAR" | "NAME" | "BPCHAR" | "CHAR" | "CSTRING" | "UNKNOWN" => DbType::Text,
        _ => DbType::Unspecified,
    }
}

/// Postgres names every unnamed SELECT item `?column?`.
///
/// SQLite uses the expression text, so `SELECT 1, 2` has distinct names.
/// Duplicate `?column?` would fail [`reject_duplicate_column_names`] even
/// though the cells are positional. Guest aliases that collide (`SELECT x, x`)
/// are left unchanged and still fail closed.
fn uniquify_postgres_anonymous_columns(columns: &mut [DbColumn]) {
    let n = columns.iter().filter(|c| c.name == "?column?").count();
    if n <= 1 {
        return;
    }
    let mut i = 0usize;
    for col in columns.iter_mut() {
        if col.name == "?column?" {
            col.name = format!("_bc_anon_{i}");
            i += 1;
        }
    }
}

/// Fails when two positional columns share a name.
///
/// # Errors
///
/// Returns [`DbErr::Custom`] when a duplicate column name is present.
fn reject_duplicate_column_names(columns: &[DbColumn]) -> Result<(), DbErr> {
    let mut seen = HashSet::new();
    for col in columns {
        if !col.name.is_empty() && !seen.insert(col.name.as_str()) {
            return Err(DbErr::Custom(format!(
                "duplicate column name `{}`",
                col.name
            )));
        }
    }
    Ok(())
}

/// Fails when the Cap'n-encoded [`StatementResult`] exceeds `max_result_bytes`.
///
/// # Returns
///
/// The encoded size of `result` in bytes when it is within the cap.
///
/// # Errors
///
/// Returns when the encoded result cannot be serialized (including TEXT
/// U+0000) or exceeds `max_result_bytes`.
fn reject_statement_result_bytes(
    result: &StatementResult,
    max_result_bytes: u32,
) -> Result<usize, DbErr> {
    let used = encoded_statement_result_bytes(result)
        .map_err(|err| DbErr::Custom(err.to_string()))?
        .len();
    if max_result_bytes == 0 {
        return Ok(used);
    }
    let cap = usize::try_from(max_result_bytes).unwrap_or(usize::MAX);
    if used > cap {
        let used = u64::try_from(used).unwrap_or(u64::MAX);
        return Err(DbErr::Custom(
            LimitExceeded::new("maxResultBytes", u64::from(max_result_bytes), used).to_message(),
        ));
    }
    Ok(used)
}

/// Running whole-batch result budget of one atomic request.
///
/// Every statement result an atomic batch produces is retained until the
/// reply is encoded, so the whole-reply cap (`max_atomic_result_bytes`) is
/// enforced while the batch runs, not only after it: each statement is held
/// to the smaller of `max_result_bytes` and what is left of the whole-batch
/// budget, and the batch fails as soon as the admitted results would exceed
/// it. A statement is charged what it adds to the encoded reply, not its
/// standalone message size (see [`Self::STANDALONE_FRAMING_BYTES`]), so a
/// batch the negotiated budget admits is not rejected early; the reply's
/// own framing comes on top, so the caller still checks the whole encoded
/// reply at the end.
#[derive(Clone, Copy, Debug)]
struct BatchByteBudget {
    /// Negotiated per-statement and whole-reply caps (`0` = unlimited).
    caps: ExecCaps,
    /// Bytes the admitted statement results add to the encoded reply.
    used: usize,
}

impl BatchByteBudget {
    /// Bytes a standalone `StatementResult` message carries that its
    /// embedded copy in an `ExecuteReply` does not: the single-segment
    /// table and the root pointer, one word each. Pinned against the
    /// encoder by `a_statement_result_embeds_without_its_standalone_framing`.
    const STANDALONE_FRAMING_BYTES: usize = 16;

    /// Starts an empty budget under `caps`.
    fn new(caps: ExecCaps) -> Self {
        Self { caps, used: 0 }
    }

    /// Bytes a statement result whose standalone encoding is `encoded_len`
    /// bytes long adds to the encoded reply.
    fn embedded_len(encoded_len: usize) -> usize {
        encoded_len.saturating_sub(Self::STANDALONE_FRAMING_BYTES)
    }

    /// Whole-batch bytes still available, or `None` when the whole-reply cap
    /// is unlimited.
    fn remaining(&self) -> Option<usize> {
        if self.caps.max_atomic_result_bytes == 0 {
            return None;
        }
        let cap = usize::try_from(self.caps.max_atomic_result_bytes).unwrap_or(usize::MAX);
        Some(cap.saturating_sub(self.used))
    }

    /// Caps for the next statement: `max_result_bytes` clamped to the
    /// remaining whole-batch budget plus the standalone framing the
    /// per-statement check measures (so an exhausted budget leaves only
    /// that framing allowance and fails the next result instead of lifting
    /// its cap).
    fn statement_caps(&self) -> ExecCaps {
        let mut caps = self.caps;
        if let Some(remaining) = self.remaining() {
            let remaining = u32::try_from(remaining.saturating_add(Self::STANDALONE_FRAMING_BYTES))
                .unwrap_or(u32::MAX);
            caps.max_result_bytes = if caps.max_result_bytes == 0 {
                remaining
            } else {
                caps.max_result_bytes.min(remaining)
            };
        }
        caps
    }

    /// Charges one admitted statement result whose standalone encoding is
    /// `encoded_len` bytes long.
    ///
    /// # Errors
    ///
    /// Returns a `maxAtomicResultBytes` limit error when the admitted
    /// results exceed the whole-batch budget.
    fn admit(&mut self, encoded_len: usize) -> Result<(), DbErr> {
        self.used = self.used.saturating_add(Self::embedded_len(encoded_len));
        if self.caps.max_atomic_result_bytes > 0 {
            let cap = usize::try_from(self.caps.max_atomic_result_bytes).unwrap_or(usize::MAX);
            if self.used > cap {
                return Err(self.whole_batch_error(self.used));
            }
        }
        Ok(())
    }

    /// Names the whole-batch budget in a `maxResultBytes` error that the
    /// clamped per-statement cap raised, so the guest learns which limit it
    /// hit; any other error passes through unchanged.
    fn rewrite(&self, err: DbErr) -> DbErr {
        let DbErr::Custom(message) = &err else {
            return err;
        };
        let Some(limit) = LimitExceeded::from_message(message) else {
            return err;
        };
        if limit.limit != "maxResultBytes" {
            return err;
        }
        let stmt_cap = self.statement_caps().max_result_bytes;
        let whole_budget_binds =
            self.caps.max_result_bytes == 0 || stmt_cap < self.caps.max_result_bytes;
        if !whole_budget_binds || u64::from(stmt_cap) != limit.cap {
            return err;
        }
        let used = Self::embedded_len(usize::try_from(limit.used).unwrap_or(usize::MAX))
            .saturating_add(self.used);
        self.whole_batch_error(used)
    }

    /// The `maxAtomicResultBytes` limit error for `used` admitted bytes.
    fn whole_batch_error(&self, used: usize) -> DbErr {
        DbErr::Custom(
            LimitExceeded::new(
                "maxAtomicResultBytes",
                u64::from(self.caps.max_atomic_result_bytes),
                u64::try_from(used).unwrap_or(u64::MAX),
            )
            .to_message(),
        )
    }
}

/// Rejects BookclerkSQL TEXT that contains U+0000 (BYTES may contain 0x00).
///
/// # Errors
///
/// Returns [`DbErr::Custom`] when `stmt.sql` or a TEXT bind contains U+0000,
/// or an execute-many statement is malformed.
fn reject_nonportable_statement(index: usize, stmt: &TypedDbStatement) -> Result<(), DbErr> {
    require_portable_text(&stmt.sql)
        .map_err(|err| DbErr::Custom(format!("statement {index}: {err}")))?;
    bookclerk_plugin_abi::validate_execute_many_shape(index, stmt)
        .map_err(|err| DbErr::Custom(err.to_string()))?;
    for set in stmt.bind_sets() {
        require_portable_text_binds(set)
            .map_err(|err| DbErr::Custom(format!("statement {index}: {err}")))?;
    }
    Ok(())
}

/// Rejects U+0000 in every statement SQL string and TEXT bind of `req`.
///
/// # Errors
///
/// Returns [`DbErr::Custom`] when any statement SQL or TEXT bind contains
/// U+0000.
fn reject_nonportable_text(req: &ExecuteRequest) -> Result<(), DbErr> {
    for (i, stmt) in req.statements.iter().enumerate() {
        reject_nonportable_statement(i, stmt)?;
    }
    Ok(())
}

/// Positional cells from one engine row (proxy rows looked up by recorded name).
///
/// # Errors
///
/// Returns [`DbErr`] when a column is missing or a cell cannot be decoded.
fn db_values_from_query_result(
    row: &QueryResult,
    columns: &[DbColumn],
) -> Result<Vec<DbValue>, DbErr> {
    if let Some(proxy) = row.try_as_proxy_row() {
        let mut values = Vec::with_capacity(columns.len());
        for col in columns {
            let sea = proxy.values.get(&col.name).ok_or_else(|| {
                DbErr::Custom(format!("result row missing column `{}`", col.name))
            })?;
            values.push(db_value_for_column(sea, col)?);
        }
        return Ok(values);
    }
    let mut values = Vec::with_capacity(columns.len());
    for (i, col) in columns.iter().enumerate() {
        let sea = sea_value_from_index(row, i, col.db_type).map_err(|err| {
            DbErr::Custom(format!(
                "{err}; column `{}` declared {:?}",
                col.name, col.db_type
            ))
        })?;
        values.push(db_value_for_column(&sea, col)?);
    }
    Ok(values)
}

/// Converts a SeaORM cell, normalizing against the declared column type.
///
/// Declared metadata decides the observable variant (typed NULLs, `Boolean`
/// for `0`/`1` in BOOL columns) so every adapter reports identical
/// `DbValue`s — see
/// [`bookclerk_plugin_abi::normalize_db_value_for_column`].
///
/// # Errors
///
/// Returns [`DbErr`] when the SeaORM value is outside the universal domain.
fn db_value_for_column(sea: &SeaValue, col: &DbColumn) -> Result<DbValue, DbErr> {
    let value = db_value_from_sea(sea).map_err(DbErr::Custom)?;
    Ok(bookclerk_plugin_abi::normalize_db_value_for_column(
        value,
        col.db_type,
    ))
}

/// Decodes one positional cell without going through a name-keyed map.
///
/// `Option<T>` succeeds for every SQL NULL, so the declared [`DbType`] is tried
/// first. Untyped nulls stay `Null(Unspecified)` rather than the first match
/// (`Bytes`).
///
/// # Errors
///
/// Returns [`DbErr`] when the cell cannot be decoded for any preferred type.
fn sea_value_from_index(row: &QueryResult, idx: usize, prefer: DbType) -> Result<SeaValue, DbErr> {
    let order: &[DbType] = match prefer {
        DbType::Bytes => &[
            DbType::Bytes,
            DbType::Int64,
            DbType::Float64,
            DbType::Text,
            DbType::Bool,
        ],
        DbType::Int64 | DbType::Bool => &[
            DbType::Int64,
            DbType::Bool,
            DbType::Float64,
            DbType::Text,
            DbType::Bytes,
        ],
        DbType::Float64 => &[
            DbType::Float64,
            DbType::Int64,
            DbType::Text,
            DbType::Bytes,
            DbType::Bool,
        ],
        DbType::Text | DbType::Unspecified => &[
            DbType::Int64,
            DbType::Float64,
            DbType::Text,
            DbType::Bool,
            DbType::Bytes,
        ],
    };
    let mut saw_null = false;
    for ty in order {
        match ty {
            DbType::Bytes => {
                if let Ok(v) = row.try_get_by_index::<Option<Vec<u8>>>(idx) {
                    if v.is_some() {
                        return Ok(SeaValue::Bytes(v));
                    }
                    saw_null = true;
                }
            }
            DbType::Int64 => {
                if let Ok(v) = row.try_get_by_index::<Option<i64>>(idx) {
                    if v.is_some() {
                        return Ok(SeaValue::BigInt(v));
                    }
                    saw_null = true;
                }
                if let Ok(v) = row.try_get_by_index::<Option<i32>>(idx) {
                    if let Some(n) = v {
                        return Ok(SeaValue::BigInt(Some(i64::from(n))));
                    }
                    saw_null = true;
                }
                if let Ok(v) = row.try_get_by_index::<Option<i16>>(idx) {
                    if let Some(n) = v {
                        return Ok(SeaValue::BigInt(Some(i64::from(n))));
                    }
                    saw_null = true;
                }
            }
            DbType::Float64 => {
                if let Ok(v) = row.try_get_by_index::<Option<f64>>(idx) {
                    if v.is_some() {
                        return Ok(SeaValue::Double(v));
                    }
                    saw_null = true;
                }
            }
            DbType::Text => {
                if let Ok(v) = row.try_get_by_index::<Option<String>>(idx) {
                    if v.is_some() {
                        return Ok(SeaValue::String(v));
                    }
                    saw_null = true;
                }
            }
            DbType::Bool => {
                if let Ok(v) = row.try_get_by_index::<Option<bool>>(idx) {
                    if v.is_some() {
                        return Ok(SeaValue::Bool(v));
                    }
                    saw_null = true;
                }
            }
            DbType::Unspecified => {}
        }
    }
    if saw_null {
        return Ok(match prefer {
            DbType::Bytes => SeaValue::Bytes(None),
            DbType::Int64 | DbType::Bool => SeaValue::BigInt(None),
            DbType::Float64 => SeaValue::Double(None),
            DbType::Text | DbType::Unspecified => SeaValue::String(None),
        });
    }
    Err(DbErr::Custom(format!(
        "column {idx} is outside the universal DbValue domain"
    )))
}

/// Run a typed atomic batch on an existing SeaORM connection.
///
/// Encodes the [`ExecuteReply`] **before** COMMIT. Encoding or result-budget
/// failures roll the transaction back.
///
/// # Errors
///
/// Returns [`DbErr`] when a statement fails, the encoded reply exceeds
/// `max_atomic_result_bytes`, TEXT contains U+0000, or the session is
/// interrupted.
pub async fn execute_typed_on_session(
    db: &DatabaseConnection,
    req: &ExecuteRequest,
    guest_receipt: GuestReceiptPersist,
    timing_source: &str,
    caps: impl Into<ExecCaps>,
    session: AtomicSession,
) -> Result<ExecuteReply, DbErr> {
    let engine = PhysicalEngine::from_adapter_backend(db.get_database_backend());
    let type_env = session.type_env.clone();
    let mut envelope = stamp_adapter_execute(req.clone(), &type_env)?;
    envelope.guest_receipt = guest_receipt;
    execute_typed_envelope(engine, db, &envelope, timing_source, caps, session).await
}

/// [`execute_typed_on_session`] using host-private proofs already stamped on `envelope`.
///
/// Envelope proofs are required 1:1 with `envelope.request.statements`. Catalog
/// changes after admission must not rebuild lowering. Pre-admission public
/// execute uses [`execute_typed_on_session`], which may typecheck.
///
/// # Errors
///
/// Returns [`DbErr`] when proofs are missing or mismatched, a statement fails,
/// the encoded reply exceeds `max_atomic_result_bytes`, or the session is
/// interrupted.
pub async fn execute_typed_envelope(
    engine: PhysicalEngine,
    db: &DatabaseConnection,
    envelope: &AdapterExecuteRequest,
    timing_source: &str,
    caps: impl Into<ExecCaps>,
    session: AtomicSession,
) -> Result<ExecuteReply, DbErr> {
    if envelope.proofs.len() != envelope.request.statements.len() {
        return Err(DbErr::Custom(format!(
            "host execute envelope proofs must match statement count ({} proofs, {} statements)",
            envelope.proofs.len(),
            envelope.request.statements.len()
        )));
    }
    envelope
        .require_proofs()
        .map_err(|err| DbErr::Custom(err.to_string()))?;
    execute_typed_on_session_proofs(
        engine,
        db,
        &envelope.request,
        envelope.guest_receipt.clone(),
        &envelope.proofs,
        timing_source,
        caps,
        session,
        true,
        EnvelopeHints::of(envelope),
    )
    .await
}

/// What an envelope asks of its transaction besides the statements: the
/// commit notices to publish, the named locks to take before the first
/// statement, and the statements that are skip-locked claims.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct EnvelopeHints<'a> {
    /// Wake-up hints published when the transaction commits.
    notices: &'a [DbCommitNotice],
    /// Locks taken before the first statement ([`crate::locks`]).
    locks: &'a [bookclerk_plugin_abi::TxnLockName],
    /// Wire indexes of the skip-locked claim statements.
    skip_locked: &'a [u32],
}

impl<'a> EnvelopeHints<'a> {
    /// The hints `envelope` carries.
    fn of(envelope: &'a AdapterExecuteRequest) -> Self {
        Self {
            notices: &envelope.commit_notices,
            locks: &envelope.locks,
            skip_locked: &envelope.skip_locked_statements,
        }
    }

    /// Whether the statement at wire index `index` is a skip-locked claim.
    fn skips_locked(&self, index: usize) -> bool {
        u32::try_from(index).is_ok_and(|i| self.skip_locked.contains(&i))
    }

    /// `lowered` with the skip-locked clause when statement `index` is a
    /// claim ([`crate::locks::lower_skip_locked`]).
    fn lower_claim(
        &self,
        backend: sea_orm::DatabaseBackend,
        index: usize,
        lowered: String,
    ) -> Result<String, DbErr> {
        if self.skips_locked(index) {
            crate::locks::lower_skip_locked(backend, lowered)
        } else {
            Ok(lowered)
        }
    }
}

/// True when `envelope` may stream its rows as the engine produces them:
/// every statement is a `SELECT` returning rows and no guest receipt is
/// written, so nothing the batch reports can depend on a commit that has
/// not happened yet. Any other batch is answered only once it committed.
#[must_use]
pub fn streams_incrementally(envelope: &AdapterExecuteRequest) -> bool {
    envelope.guest_receipt.is_absent()
        && envelope.locks.is_empty()
        && !envelope.request.statements.is_empty()
        && envelope.request.statements.iter().all(|stmt| {
            let select = match stmt.kind {
                DbPlanStatementKind::Select => true,
                DbPlanStatementKind::Execute | DbPlanStatementKind::Returning => false,
            };
            let rows = match stmt.result_selection {
                DbResultSelection::Rows => true,
                DbResultSelection::Discard | DbResultSelection::AffectedRows => false,
            };
            select && rows
        })
}

/// [`execute_typed_envelope`] for a read-only batch
/// ([`streams_incrementally`]) that sends its frames to `sink` as the engine
/// produces rows: the head, then each statement and its rows a page at a
/// time. The caller sends the final frame: `End` with the returned reply's
/// timing, or `Err`.
///
/// # Returns
///
/// The batch's reply with every statement's columns and no rows (they went
/// to `sink`).
///
/// # Errors
///
/// Returns [`DbErr`] when the batch writes or writes a receipt, when proofs
/// are missing, a statement fails, a result passes the caps, or `sink`'s
/// reader has gone away.
pub async fn execute_typed_envelope_streamed(
    engine: PhysicalEngine,
    db: &DatabaseConnection,
    envelope: &AdapterExecuteRequest,
    timing_source: &str,
    caps: impl Into<ExecCaps>,
    session: AtomicSession,
    sink: &bookclerk_plugin_abi::ExecuteStreamWriter,
) -> Result<ExecuteReply, DbErr> {
    if !streams_incrementally(envelope) {
        return Err(DbErr::Custom(
            "only a batch of reads without a receipt streams its rows before commit".into(),
        ));
    }
    if envelope.proofs.len() != envelope.request.statements.len() {
        return Err(DbErr::Custom(format!(
            "host execute envelope proofs must match statement count ({} proofs, {} statements)",
            envelope.proofs.len(),
            envelope.request.statements.len()
        )));
    }
    envelope
        .require_proofs()
        .map_err(|err| DbErr::Custom(err.to_string()))?;
    let req = &envelope.request;
    reject_nonportable_text(req)?;
    let caps = caps.into();
    session.check(AtomicInterruptPhase::BeforeBegin)?;
    let budget = ExecBudget::with_result_caps(
        session.deadline_unix_ms,
        caps.max_result_rows,
        caps.max_result_bytes,
        session.cancel.clone(),
    );
    let seen_budget = Arc::clone(&budget);
    let result = with_exec_budget(Arc::clone(&budget), || {
        execute_typed_body(
            engine,
            db,
            req,
            timing_source,
            caps,
            session,
            None::<fn(ExecuteReply) -> Result<Vec<TypedDbStatement>, DbErr>>,
            None,
            &envelope.proofs,
            true,
            Some(sink),
            EnvelopeHints::of(envelope),
        )
    })
    .await;
    record_query_rows_seen(seen_budget.rows_seen());
    result
}

/// [`execute_typed_envelope`] selecting the physical engine from `db`.
///
/// In-process sqlite/postgres tests call this instead of naming
/// [`PhysicalEngine`] in host/library code. Production RPC paths send the
/// envelope to adapter `execute` and must not call this on the sqlite-shaped
/// proxy.
///
/// # Errors
///
/// Returns [`DbErr`] when proofs are missing or mismatched, a statement fails,
/// the encoded reply exceeds `max_atomic_result_bytes`, or the session is
/// interrupted.
pub async fn execute_typed_envelope_on_connection(
    db: &DatabaseConnection,
    envelope: &AdapterExecuteRequest,
    caps: impl Into<ExecCaps>,
    session: AtomicSession,
) -> Result<ExecuteReply, DbErr> {
    let engine = PhysicalEngine::from_adapter_backend(db.get_database_backend());
    execute_typed_envelope(engine, db, envelope, engine.timing_source(), caps, session).await
}

/// [`execute_typed_on_open_envelope`] selecting the physical engine from `conn`.
///
/// # Errors
///
/// Returns [`DbErr`] when proofs are missing, a statement fails, or the encoded
/// reply exceeds `max_atomic_result_bytes`.
pub async fn execute_typed_on_open_connection<C>(
    conn: &C,
    envelope: &AdapterExecuteRequest,
    caps: impl Into<ExecCaps>,
    session: AtomicSession,
) -> Result<ExecuteReply, DbErr>
where
    C: ConnectionTrait + StreamTrait,
{
    let engine = PhysicalEngine::from_adapter_backend(ConnectionTrait::get_database_backend(conn));
    let batch = execute_typed_on_open_envelope(
        engine,
        conn,
        envelope,
        engine.timing_source(),
        caps,
        session,
    );
    // The adapter's own statements, not the store's, for the begin gate.
    #[cfg(feature = "test-support")]
    let batch = crate::begin_gate::with_batch_in_progress(batch);
    batch.await
}

/// # Errors
///
/// Returns [`DbErr`] when a statement fails, encoding fails, or COMMIT fails.
#[allow(clippy::too_many_arguments)]
async fn execute_typed_on_session_proofs(
    engine: PhysicalEngine,
    db: &DatabaseConnection,
    req: &ExecuteRequest,
    guest_receipt: GuestReceiptPersist,
    stamped: &[ResolvedStatement],
    timing_source: &str,
    caps: impl Into<ExecCaps>,
    session: AtomicSession,
    require_stamped: bool,
    hints: EnvelopeHints<'_>,
) -> Result<ExecuteReply, DbErr> {
    reject_nonportable_text(req)?;
    if guest_receipt.is_absent() {
        let caps = caps.into();
        session.check(AtomicInterruptPhase::BeforeBegin)?;
        let budget = ExecBudget::with_result_caps(
            session.deadline_unix_ms,
            caps.max_result_rows,
            caps.max_result_bytes,
            session.cancel.clone(),
        );
        let seen_budget = Arc::clone(&budget);
        let result = with_exec_budget(Arc::clone(&budget), || {
            execute_typed_body(
                engine,
                db,
                req,
                timing_source,
                caps,
                session,
                None::<fn(ExecuteReply) -> Result<Vec<TypedDbStatement>, DbErr>>,
                None,
                stamped,
                require_stamped,
                None,
                hints,
            )
        })
        .await;
        record_query_rows_seen(seen_budget.rows_seen());
        return result;
    }
    let hint = guest_receipt;
    let guest_hash = hint.guest_request_hash.clone();
    let guest_len = usize::try_from(hint.guest_statement_len).unwrap_or(usize::MAX);
    let read_only = crate::guest_receipt::guest_batch_is_read_only(req, guest_len);
    execute_typed_on_session_then_proofs(
        engine,
        db,
        req,
        timing_source,
        caps,
        session,
        move |partial| {
            crate::guest_receipt::guest_receipt_finalize_stmts(
                &partial,
                guest_len,
                &hint.guest_request_hash,
                read_only,
            )
        },
        Some(guest_hash),
        stamped,
        require_stamped,
        hints,
    )
    .await
}

/// Like [`execute_typed_on_session`], running extra statements in the same transaction
/// before COMMIT (used to persist guest replay payloads on `bookclerk_receipts`).
///
/// `guest_hash` is the guest `requestHash` used to decide whether a claimed
/// prior receipt should resume remaining guest SQL instead of skipping it.
///
/// # Errors
///
/// Returns [`DbErr`] when a statement fails, `then` fails, encoding fails, or COMMIT fails.
pub async fn execute_typed_on_session_then<F>(
    db: &DatabaseConnection,
    req: &ExecuteRequest,
    timing_source: &str,
    caps: impl Into<ExecCaps>,
    session: AtomicSession,
    then: F,
    guest_hash: Option<String>,
) -> Result<ExecuteReply, DbErr>
where
    F: FnOnce(ExecuteReply) -> Result<Vec<TypedDbStatement>, DbErr>,
{
    let engine = PhysicalEngine::from_adapter_backend(db.get_database_backend());
    let type_env = session.type_env.clone();
    let envelope = stamp_adapter_execute(req.clone(), &type_env)?;
    execute_typed_on_session_then_proofs(
        engine,
        db,
        &envelope.request,
        timing_source,
        caps,
        session,
        then,
        guest_hash,
        &envelope.proofs,
        true,
        EnvelopeHints::default(),
    )
    .await
}

/// # Errors
///
/// Returns [`DbErr`] when a statement fails, `then` fails, encoding fails, or
/// COMMIT fails.
#[allow(clippy::too_many_arguments)]
async fn execute_typed_on_session_then_proofs<F>(
    engine: PhysicalEngine,
    db: &DatabaseConnection,
    req: &ExecuteRequest,
    timing_source: &str,
    caps: impl Into<ExecCaps>,
    session: AtomicSession,
    then: F,
    guest_hash: Option<String>,
    stamped: &[ResolvedStatement],
    require_stamped: bool,
    hints: EnvelopeHints<'_>,
) -> Result<ExecuteReply, DbErr>
where
    F: FnOnce(ExecuteReply) -> Result<Vec<TypedDbStatement>, DbErr>,
{
    let caps = caps.into();
    session.check(AtomicInterruptPhase::BeforeBegin)?;
    let budget = ExecBudget::with_result_caps(
        session.deadline_unix_ms,
        caps.max_result_rows,
        caps.max_result_bytes,
        session.cancel.clone(),
    );
    let seen_budget = Arc::clone(&budget);
    let result = with_exec_budget(Arc::clone(&budget), || {
        execute_typed_body(
            engine,
            db,
            req,
            timing_source,
            caps,
            session,
            Some(then),
            guest_hash,
            stamped,
            require_stamped,
            None,
            hints,
        )
    })
    .await;
    record_query_rows_seen(seen_budget.rows_seen());
    result
}

/// Run a typed batch on an already-open transaction (no BEGIN/COMMIT).
///
/// Used by nested SeaORM work: the guest interactive txn is already open, so
/// a second `executeAtomic` BEGIN would fail. The batch runs inside a
/// `SAVEPOINT`; statement, encoding, or budget failures roll back to that
/// savepoint so a later outer `commit()` cannot persist a partial batch.
///
/// # Errors
///
/// Returns [`DbErr`] when a statement fails or the encoded reply exceeds
/// `max_atomic_result_bytes`.
pub async fn execute_typed_on_txn(
    txn: &DatabaseTransaction,
    req: &ExecuteRequest,
    timing_source: &str,
    caps: impl Into<ExecCaps>,
    session: AtomicSession,
) -> Result<ExecuteReply, DbErr> {
    let engine = PhysicalEngine::from_adapter_backend(ConnectionTrait::get_database_backend(txn));
    let envelope = stamp_adapter_execute(req.clone(), &session.type_env)?;
    execute_typed_on_txn_envelope(engine, txn, &envelope, timing_source, caps, session).await
}

/// [`execute_typed_on_txn`] with a host-only guest-receipt persist hint and proofs.
///
/// Finalize SQL runs inside the nested savepoint before returning, so an outer
/// `commit()` persists the caller-visible payload. The envelope's commit
/// notices that fire are published there too, so they reach listeners only
/// when the outer transaction commits.
///
/// # Errors
///
/// Returns [`DbErr`] when a statement fails, finalize fails, or the encoded
/// reply exceeds `max_atomic_result_bytes`.
pub async fn execute_typed_on_txn_envelope(
    engine: PhysicalEngine,
    txn: &DatabaseTransaction,
    envelope: &AdapterExecuteRequest,
    timing_source: &str,
    caps: impl Into<ExecCaps>,
    session: AtomicSession,
) -> Result<ExecuteReply, DbErr> {
    let caps = caps.into();
    if envelope.request.statements.is_empty() {
        return Err(DbErr::Custom(
            "executeAtomic statements must be non-empty".into(),
        ));
    }
    envelope
        .require_proofs()
        .map_err(|err| DbErr::Custom(err.to_string()))?;
    session.check(AtomicInterruptPhase::BetweenStatements)?;
    let budget = ExecBudget::with_result_caps(
        session.deadline_unix_ms,
        caps.max_result_rows,
        caps.max_result_bytes,
        session.cancel.clone(),
    );
    let seen_budget = Arc::clone(&budget);
    let persist = envelope.guest_receipt.clone();
    let result = with_exec_budget(Arc::clone(&budget), || {
        nested_savepoint(txn, || async {
            let reply = execute_typed_join_body(
                engine,
                txn,
                &envelope.request,
                EnvelopeHints::of(envelope),
                timing_source,
                caps,
                session,
                persist,
                &envelope.proofs,
                true,
                true,
            )
            .await?;
            // Inside the savepoint: delivered when the outer transaction
            // commits, dropped with the savepoint or the transaction.
            crate::notify::publish_commit_notices(
                txn,
                ConnectionTrait::get_database_backend(txn),
                &envelope.commit_notices,
                &reply.statements,
            )
            .await?;
            Ok(reply)
        })
    })
    .await;
    record_query_rows_seen(seen_budget.rows_seen());
    result
}

/// Run a stamped envelope on an already-open connection (no BEGIN/COMMIT).
///
/// In-process postgres tests use this when the caller already holds a SeaORM
/// connection or transaction and must physically lower canonical SQL. Host
/// RPC/proxy paths must not call this — they send [`AdapterExecuteRequest`].
///
/// Binding catalog companions are skipped: leftover DML and restore DDL run
/// against a catalog the caller already applied (`apply_host_schema` or
/// [`bookclerk_plugin_abi::catalog_companions`]). Re-inserting those rows
/// conflicts with `bookclerk_sql_catalog_pkey`. Postgres identity companions
/// still run so restore can recreate `bookclerk_identity` after dropping it.
///
/// # Errors
///
/// Returns [`DbErr`] when proofs are missing, a statement fails, or the encoded
/// reply exceeds `max_atomic_result_bytes`.
pub async fn execute_typed_on_open_envelope<C>(
    engine: PhysicalEngine,
    conn: &C,
    envelope: &AdapterExecuteRequest,
    timing_source: &str,
    caps: impl Into<ExecCaps>,
    session: AtomicSession,
) -> Result<ExecuteReply, DbErr>
where
    C: ConnectionTrait + StreamTrait,
{
    let caps = caps.into();
    if envelope.request.statements.is_empty() {
        return Err(DbErr::Custom(
            "executeAtomic statements must be non-empty".into(),
        ));
    }
    envelope
        .require_proofs()
        .map_err(|err| DbErr::Custom(err.to_string()))?;
    session.check(AtomicInterruptPhase::BetweenStatements)?;
    let budget = ExecBudget::with_result_caps(
        session.deadline_unix_ms,
        caps.max_result_rows,
        caps.max_result_bytes,
        session.cancel.clone(),
    );
    let seen_budget = Arc::clone(&budget);
    let persist = envelope.guest_receipt.clone();
    let result = with_exec_budget(Arc::clone(&budget), || {
        execute_typed_join_body(
            engine,
            conn,
            &envelope.request,
            EnvelopeHints::of(envelope),
            timing_source,
            caps,
            session,
            persist,
            &envelope.proofs,
            true,
            false,
        )
    })
    .await;
    record_query_rows_seen(seen_budget.rows_seen());
    let reply = result?;
    // Inside the open transaction: delivered when it commits, dropped when
    // it rolls back.
    crate::notify::publish_commit_notices(
        conn,
        ConnectionTrait::get_database_backend(conn),
        &envelope.commit_notices,
        &reply.statements,
    )
    .await?;
    Ok(reply)
}

/// Savepoint name for one nested `executeAtomic` on an open transaction.
const NESTED_ATOMIC_SAVEPOINT: &str = "bookclerk_nested_atomic";

/// Runs `f` inside `SAVEPOINT bookclerk_nested_atomic` and rolls back to it
/// on any error so a later outer commit cannot persist a partial batch.
///
/// # Errors
///
/// Returns [`DbErr`] when savepoint setup, `f`, or savepoint release fails.
async fn nested_savepoint<F, Fut, T>(txn: &DatabaseTransaction, f: F) -> Result<T, DbErr>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<T, DbErr>>,
{
    let backend = ConnectionTrait::get_database_backend(txn);
    txn.execute_raw(Statement::from_string(
        backend,
        format!("SAVEPOINT {NESTED_ATOMIC_SAVEPOINT}"),
    ))
    .await?;
    match f().await {
        Ok(value) => {
            let release_err = if consume_savepoint_release_injection() {
                Some(DbErr::Custom(
                    "database savepoint RELEASE failed: injected savepoint RELEASE failure".into(),
                ))
            } else {
                txn.execute_raw(Statement::from_string(
                    backend,
                    format!("RELEASE SAVEPOINT {NESTED_ATOMIC_SAVEPOINT}"),
                ))
                .await
                .err()
            };
            if let Some(err) = release_err {
                note_commit_failed(format!("database savepoint RELEASE failed: {err}"));
                let _ = txn
                    .execute_raw(Statement::from_string(
                        backend,
                        format!("ROLLBACK TO SAVEPOINT {NESTED_ATOMIC_SAVEPOINT}"),
                    ))
                    .await;
                return Err(err);
            }
            Ok(value)
        }
        Err(err) => {
            let rollback_err = if consume_savepoint_rollback_injection() {
                Some("injected savepoint ROLLBACK failure".to_string())
            } else {
                txn.execute_raw(Statement::from_string(
                    backend,
                    format!("ROLLBACK TO SAVEPOINT {NESTED_ATOMIC_SAVEPOINT}"),
                ))
                .await
                .err()
                .map(|e| e.to_string())
            };
            let release_err = if consume_savepoint_release_injection() {
                Some("injected savepoint RELEASE failure".to_string())
            } else {
                txn.execute_raw(Statement::from_string(
                    backend,
                    format!("RELEASE SAVEPOINT {NESTED_ATOMIC_SAVEPOINT}"),
                ))
                .await
                .err()
                .map(|e| e.to_string())
            };
            if rollback_err.is_none() && release_err.is_none() {
                return Err(err);
            }
            let cleanup = [rollback_err.as_deref(), release_err.as_deref()]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("; ");
            note_commit_failed(format!(
                "database savepoint cleanup failed after inner error: {cleanup}"
            ));
            Err(DbErr::Custom(format!("{err}; {cleanup}")))
        }
    }
}

/// True when `table` has a foreign key referencing itself, which rules
/// out widening an execute-many `INSERT` (see
/// [`crate::execute_many::self_reference_sql`]); an engine the bulk path
/// does not serve answers true.
///
/// # Errors
///
/// Returns [`DbErr`] when the deadline passes or the catalog query fails.
async fn refers_to_itself<C>(
    txn: &C,
    backend: sea_orm::DatabaseBackend,
    table: &str,
    session: &AtomicSession,
) -> Result<bool, DbErr>
where
    C: ConnectionTrait,
{
    let Some(sql) = crate::execute_many::self_reference_sql(backend) else {
        return Ok(true);
    };
    bound_statement_by_deadline(txn, backend, session).await?;
    let row = txn
        .query_one_raw(Statement::from_sql_and_values(
            backend,
            sql,
            [SeaValue::from(table.to_string())],
        ))
        .await?;
    Ok(row.is_some())
}

/// The bulk shape of an execute-many `INSERT` behind the host's receipt
/// gate, and the operation id its gate asks about, or `None` when the
/// statement is anything else.
fn gated_bulk_insert<'a>(
    backend: sea_orm::DatabaseBackend,
    sql: &str,
    stmt: &'a TypedDbStatement,
    width: usize,
) -> Option<(crate::execute_many::BulkInsert, &'a DbValue)> {
    let plain = crate::execute_many::ungate_insert(backend, sql, width)?;
    let shape = crate::execute_many::bulk_insert_shape(backend, &plain, width.checked_sub(1)?)?;
    // An insert that writes receipts could close its own gate.
    if shape.target().eq_ignore_ascii_case("bookclerk_receipts") {
        return None;
    }
    let operation_id = crate::execute_many::shared_gate_bind(&stmt.parameter_sets)?;
    Some((shape, operation_id))
}

/// Runs one execute-many statement ([`bookclerk_plugin_abi::db_execute_many`])
/// whose single-row SQL is already lowered.
///
/// A qualifying `INSERT` goes as multi-row chunks
/// ([`crate::execute_many::bulk_insert_shape`]), one behind a plugin's
/// receipt gate too, once the gate is found open; anything else runs the same
/// SQL once per parameter set, so the engine reuses its prepared form. The
/// result is what running the sets one by one gives: summed `rowsAffected`
/// and, for `RETURNING`, the rows in set order under the statement's row and
/// byte caps.
///
/// # Errors
///
/// Returns [`DbErr`] when a set fails, the deadline passes or the batch is
/// cancelled between sets, or the result exceeds a cap.
async fn run_execute_many<C>(
    txn: &C,
    backend: sea_orm::DatabaseBackend,
    sql: &str,
    stmt: &TypedDbStatement,
    row_cap: u32,
    stmt_caps: ExecCaps,
    session: &AtomicSession,
) -> Result<(StatementResult, usize), DbErr>
where
    C: ConnectionTrait + StreamTrait,
{
    let returns_rows = matches!(stmt.result_selection, DbResultSelection::Rows)
        && !matches!(stmt.kind, DbPlanStatementKind::Execute);
    if returns_rows {
        return run_execute_many_returning(txn, backend, sql, stmt, row_cap, stmt_caps, session)
            .await;
    }
    let width = stmt.parameter_sets.first().map_or(0, Vec::len);
    let execute = matches!(stmt.kind, DbPlanStatementKind::Execute);
    let mut bulk = execute
        .then(|| crate::execute_many::bulk_insert_shape(backend, sql, width))
        .flatten();
    // A plugin's insert carries the host's receipt gate, whose bind is the
    // last of every set and is not sent with the plain chunks.
    let mut gate = None;
    let mut sent = width;
    if execute && bulk.is_none() {
        if let Some((shape, operation_id)) = gated_bulk_insert(backend, sql, stmt, width) {
            bulk = Some(shape);
            gate = Some(operation_id);
            sent = width.saturating_sub(1);
        }
    }
    if let Some(shape) = &bulk {
        if refers_to_itself(txn, backend, shape.target(), session).await? {
            bulk = None;
        }
    }
    let mut affected = 0u64;
    // Asked only for a statement that is still widened; run once per set,
    // each set carries its own gate.
    let gate_closed = match gate.filter(|_| bulk.is_some()) {
        Some(operation_id) => {
            bound_statement_by_deadline(txn, backend, session).await?;
            txn.query_one_raw(Statement::from_sql_and_values(
                backend,
                crate::execute_many::receipt_gate_sql(backend),
                [db_value_to_sea(operation_id)],
            ))
            .await?
            .is_some()
        }
        None => false,
    };
    match bulk {
        // The operation has its receipt already, so no set inserts.
        Some(_) if gate_closed => {}
        Some(shape) => {
            for chunk in stmt.parameter_sets.chunks(shape.rows_per_chunk()) {
                session.check(AtomicInterruptPhase::BetweenStatements)?;
                bound_statement_by_deadline(txn, backend, session).await?;
                let values: Vec<SeaValue> = chunk
                    .iter()
                    .flat_map(|set| set.iter().take(sent))
                    .map(db_value_to_sea)
                    .collect();
                let exec = txn
                    .execute_raw(Statement::from_sql_and_values(
                        backend,
                        shape.chunk_sql(chunk.len()),
                        values,
                    ))
                    .await?;
                affected = affected.saturating_add(exec.rows_affected());
            }
        }
        None => {
            for set in &stmt.parameter_sets {
                session.check(AtomicInterruptPhase::BetweenStatements)?;
                bound_statement_by_deadline(txn, backend, session).await?;
                let values: Vec<SeaValue> = set.iter().map(db_value_to_sea).collect();
                let exec = txn
                    .execute_raw(Statement::from_sql_and_values(backend, sql, values))
                    .await?;
                affected = affected.saturating_add(exec.rows_affected());
            }
        }
    }
    let result = if matches!(stmt.result_selection, DbResultSelection::Discard) {
        StatementResult::from_affected(0)
    } else {
        StatementResult::from_affected(affected)
    };
    let encoded_len = reject_statement_result_bytes(&result, stmt_caps.max_result_bytes)?;
    Ok((result, encoded_len))
}

/// The `RETURNING` arm of [`run_execute_many`]: runs each set, converts its
/// rows at once and charges them against the statement's row and byte caps,
/// so the rows held while later sets run never exceed what the reply may
/// carry.
///
/// # Errors
///
/// Returns [`DbErr`] when a set fails, the deadline passes or the batch is
/// cancelled between sets, or the rows so far exceed `maxResultRows` or
/// `maxResultBytes`.
async fn run_execute_many_returning<C>(
    txn: &C,
    backend: sea_orm::DatabaseBackend,
    sql: &str,
    stmt: &TypedDbStatement,
    row_cap: u32,
    stmt_caps: ExecCaps,
    session: &AtomicSession,
) -> Result<(StatementResult, usize), DbErr>
where
    C: ConnectionTrait + StreamTrait,
{
    let byte_cap = usize::try_from(stmt_caps.max_result_bytes).unwrap_or(usize::MAX);
    let mut columns: Vec<DbColumn> = Vec::new();
    let mut rows: Vec<DbRow> = Vec::new();
    // Encoded bytes of the rows kept so far, without the result's header.
    let mut row_bytes = 0usize;
    for set in &stmt.parameter_sets {
        session.check(AtomicInterruptPhase::BetweenStatements)?;
        bound_statement_by_deadline(txn, backend, session).await?;
        // What this set may still use; at least one byte so `0` keeps
        // meaning "capped" rather than "uncapped".
        let mut set_caps = stmt_caps;
        if stmt_caps.max_result_bytes > 0 {
            let left = byte_cap.saturating_sub(row_bytes).max(1);
            set_caps.max_result_bytes = u32::try_from(left).unwrap_or(u32::MAX);
        }
        let values: Vec<SeaValue> = set.iter().map(db_value_to_sea).collect();
        let engine_rows = collect_capped_query_results(
            txn,
            Statement::from_sql_and_values(backend, sql, values),
            row_cap,
            set_caps.max_result_bytes,
        )
        .await?;
        let (part, part_len) =
            statement_result_from_query_results(&engine_rows, stmt.kind, set_caps, row_cap)?;
        let header_len = encoded_statement_result_bytes(&StatementResult {
            columns: part.columns.clone(),
            rows: Vec::new(),
            rows_affected: 0,
        })
        .map_err(|err| DbErr::Custom(err.to_string()))?
        .len();
        row_bytes = row_bytes.saturating_add(part_len.saturating_sub(header_len));
        if columns.is_empty() {
            columns = part.columns;
        }
        rows.extend(part.rows);
        if exceeds_result_row_cap(rows.len(), row_cap) {
            let used = u64::try_from(rows.len()).unwrap_or(u64::MAX);
            return Err(DbErr::Custom(
                LimitExceeded::new("maxResultRows", u64::from(row_cap), used).to_message(),
            ));
        }
        if stmt_caps.max_result_bytes > 0 && row_bytes > byte_cap {
            let used = u64::try_from(row_bytes).unwrap_or(u64::MAX);
            return Err(DbErr::Custom(
                LimitExceeded::new(
                    "maxResultBytes",
                    u64::from(stmt_caps.max_result_bytes),
                    used,
                )
                .to_message(),
            ));
        }
    }
    let mut result = StatementResult::from_rows(columns, rows).map_err(DbErr::Custom)?;
    result.rows_affected = rows_affected_for_kind(stmt.kind, result.rows.len());
    let encoded_len = reject_statement_result_bytes(&result, stmt_caps.max_result_bytes)?;
    Ok((result, encoded_len))
}

/// Statement loop for [`execute_typed_on_txn`] (no COMMIT / ROLLBACK).
///
/// # Errors
///
/// Returns [`DbErr`] when a statement fails, encoding fails, or a result budget is exceeded.
#[allow(clippy::too_many_arguments)]
async fn execute_typed_join_body<C>(
    engine: PhysicalEngine,
    txn: &C,
    req: &ExecuteRequest,
    hints: EnvelopeHints<'_>,
    timing_source: &str,
    caps: ExecCaps,
    session: AtomicSession,
    guest_receipt: GuestReceiptPersist,
    stamped: &[ResolvedStatement],
    require_stamped: bool,
    apply_companions: bool,
) -> Result<ExecuteReply, DbErr>
where
    C: ConnectionTrait + StreamTrait,
{
    reject_nonportable_text(req)?;
    let started = Instant::now();
    let backend = engine.backend();
    let req = req.clone();
    let sql_started = Instant::now();
    let mut env = catalog_env_for_typed(txn, &session).await?;
    let proofs = proofs_for_request(&env, &req, stamped, require_stamped)?;
    let mut statements = Vec::with_capacity(req.statements.len());
    let skip_guest_on_prior = !guest_receipt.is_absent();
    let mut budget = BatchByteBudget::new(caps);
    // Inside the open transaction (and the savepoint, on a handle), before
    // the batch's first statement; held until the transaction ends. The
    // wait is bounded by this request's deadline like any statement.
    if !hints.locks.is_empty() {
        session.check(AtomicInterruptPhase::BetweenStatements)?;
        bound_statement_by_deadline(txn, backend, &session).await?;
        crate::locks::acquire_txn_locks(txn, hints.locks).await?;
    }
    for (idx, (stmt, proof)) in req.statements.iter().zip(proofs.iter()).enumerate() {
        session.check(AtomicInterruptPhase::BetweenStatements)?;
        bound_statement_by_deadline(txn, backend, &session).await?;
        let stmt_caps = budget.statement_caps();
        let values: Vec<SeaValue> = stmt.parameters.iter().map(db_value_to_sea).collect();
        let row_cap = effective_row_cap(stmt.max_rows, caps.max_result_rows);
        let canonical = stmt.sql.clone();
        reconcile_physical(txn, backend, &proof.schema_action, &env).await?;
        let sql = if bookclerk_plugin_abi::statement_is_ddl(&canonical) {
            crate::schema_postgres::lower_binding_sql_for_backend_with(
                backend,
                &canonical,
                Some(&env),
            )
            .map_err(|err| DbErr::Custom(err.to_string()))?
            .into_owned()
        } else {
            let lowered = crate::lower::lower_canonical_sql_typed_with(
                backend,
                canonical.trim(),
                Some(proof),
                Some(&env),
            )
            .map_err(|err| DbErr::Custom(err.to_string()))?;
            let lowered = hints.lower_claim(backend, idx, lowered)?;
            if stmt.kind.wrap_select_limit() {
                cap_query_sql(&lowered, row_cap)
            } else {
                lowered
            }
        };
        let sea_stmt = Statement::from_sql_and_values(backend, &sql, values);
        let (stmt_result, encoded_len) = if stmt.is_execute_many() {
            run_execute_many(txn, backend, &sql, stmt, row_cap, stmt_caps, &session)
                .await
                .map_err(|err| budget.rewrite(err))?
        } else {
            match stmt.result_selection {
                DbResultSelection::Rows => {
                    if matches!(stmt.kind, DbPlanStatementKind::Execute) {
                        let exec = txn.execute_raw(sea_stmt).await?;
                        let result = StatementResult::from_affected(exec.rows_affected());
                        let encoded_len =
                            reject_statement_result_bytes(&result, stmt_caps.max_result_bytes)
                                .map_err(|err| budget.rewrite(err))?;
                        (result, encoded_len)
                    } else {
                        let engine_rows = collect_capped_query_results(
                            txn,
                            sea_stmt,
                            row_cap,
                            stmt_caps.max_result_bytes,
                        )
                        .await
                        .map_err(|err| budget.rewrite(err))?;
                        if engine_rows.is_empty()
                            && backend == sea_orm::DatabaseBackend::Postgres
                            && stmt.kind.wrap_select_limit()
                        {
                            // The probe gets only the time left, not a fresh
                            // timeout counted from when the SELECT began.
                            bound_statement_by_deadline(txn, backend, &session).await?;
                            record_postgres_empty_result_columns(txn, &sql, &stmt.parameters)
                                .await?;
                        }
                        statement_result_from_query_results(
                            &engine_rows,
                            stmt.kind,
                            stmt_caps,
                            row_cap,
                        )
                        .map_err(|err| budget.rewrite(err))?
                    }
                }
                DbResultSelection::AffectedRows | DbResultSelection::Discard => {
                    let exec = txn.execute_raw(sea_stmt).await?;
                    let result = if matches!(stmt.result_selection, DbResultSelection::Discard) {
                        StatementResult::from_affected(0)
                    } else {
                        StatementResult::from_affected(exec.rows_affected())
                    };
                    let encoded_len =
                        reject_statement_result_bytes(&result, stmt_caps.max_result_bytes)
                            .map_err(|err| budget.rewrite(err))?;
                    (result, encoded_len)
                }
            }
        };
        budget.admit(encoded_len)?;
        apply_binding_companions(
            txn,
            backend,
            &canonical,
            &proof.schema_action,
            apply_companions,
        )
        .await?;
        apply_schema_action_to_shared_env(&mut env, &proof.schema_action);
        statements.push(stmt_result);
        if skip_guest_on_prior
            && crate::guest_receipt::should_skip_remaining_guest_work(
                &statements,
                req.statements.len(),
                &guest_receipt.guest_request_hash,
            )
        {
            crate::guest_receipt::pad_skipped_guest_results(&mut statements, req.statements.len());
            break;
        }
    }
    if !guest_receipt.is_absent() {
        let partial = ExecuteReply {
            operation_id: req.operation_id.clone(),
            statements: statements.clone(),
            timing: DbTiming {
                attempt_elapsed_us: 0,
                db_execution_us: 0,
                db_timing_source: timing_source.to_string(),
            },
        };
        let guest_len = usize::try_from(guest_receipt.guest_statement_len).unwrap_or(usize::MAX);
        for (i, stmt) in crate::guest_receipt::guest_receipt_finalize_stmts(
            &partial,
            guest_len,
            &guest_receipt.guest_request_hash,
            crate::guest_receipt::guest_batch_is_read_only(&req, guest_len),
        )?
        .into_iter()
        .enumerate()
        {
            session.check(AtomicInterruptPhase::BetweenStatements)?;
            reject_nonportable_statement(i, &stmt)?;
            let values: Vec<SeaValue> = stmt.parameters.iter().map(db_value_to_sea).collect();
            let sql = if bookclerk_plugin_abi::statement_is_ddl(&stmt.sql) {
                stmt.sql.clone()
            } else {
                lower_canonical_sql_typed(backend, &stmt.sql, None)
                    .map_err(|err| DbErr::Custom(err.to_string()))?
            };
            let sea_stmt = Statement::from_sql_and_values(backend, &sql, values);
            txn.execute_raw(sea_stmt).await?;
        }
    }
    session.check(AtomicInterruptPhase::AroundCommit)?;
    let db_execution_us = u64::try_from(sql_started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let reply = ExecuteReply {
        operation_id: req.operation_id.clone(),
        statements,
        timing: DbTiming {
            attempt_elapsed_us: u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
            db_execution_us,
            db_timing_source: timing_source.to_string(),
        },
    };
    reply.validate_positional().map_err(DbErr::Custom)?;
    match encoded_execute_reply_bytes(&reply) {
        Ok(bytes) => {
            if caps.max_atomic_result_bytes > 0 {
                let used = bytes.len();
                let cap = usize::try_from(caps.max_atomic_result_bytes).unwrap_or(usize::MAX);
                if used > cap {
                    let used = u64::try_from(used).unwrap_or(u64::MAX);
                    return Err(DbErr::Custom(
                        LimitExceeded::new(
                            "maxAtomicResultBytes",
                            u64::from(caps.max_atomic_result_bytes),
                            used,
                        )
                        .to_message(),
                    ));
                }
            }
        }
        Err(err) => {
            return Err(DbErr::Custom(format!(
                "failed to encode ExecuteReply on open transaction: {err}"
            )));
        }
    }
    Ok(reply)
}

/// Transaction body for [`execute_typed_on_session`]: run, encode, then COMMIT.
///
/// Runs as one batch scope ([`crate::with_batch_scope`]), so an engine that
/// shares one connection keys this batch's transaction by the batch, not by
/// the Tokio task that happens to poll it.
///
/// # Errors
///
/// Returns [`DbErr`] when a statement fails, encoding fails, or COMMIT fails.
#[allow(clippy::too_many_arguments)]
async fn execute_typed_body<F>(
    engine: PhysicalEngine,
    db: &DatabaseConnection,
    req: &ExecuteRequest,
    timing_source: &str,
    caps: ExecCaps,
    session: AtomicSession,
    then: Option<F>,
    guest_hash: Option<String>,
    stamped: &[ResolvedStatement],
    require_stamped: bool,
    sink: Option<&bookclerk_plugin_abi::ExecuteStreamWriter>,
    hints: EnvelopeHints<'_>,
) -> Result<ExecuteReply, DbErr>
where
    F: FnOnce(ExecuteReply) -> Result<Vec<TypedDbStatement>, DbErr>,
{
    crate::with_batch_scope(Box::pin(execute_typed_body_in_scope(
        engine,
        db,
        req,
        timing_source,
        caps,
        session,
        then,
        guest_hash,
        stamped,
        require_stamped,
        sink,
        hints,
    )))
    .await
}

/// [`execute_typed_body`] inside its batch scope.
///
/// # Errors
///
/// See [`execute_typed_body`].
#[allow(clippy::too_many_arguments)]
async fn execute_typed_body_in_scope<F>(
    engine: PhysicalEngine,
    db: &DatabaseConnection,
    req: &ExecuteRequest,
    timing_source: &str,
    caps: ExecCaps,
    session: AtomicSession,
    then: Option<F>,
    guest_hash: Option<String>,
    stamped: &[ResolvedStatement],
    require_stamped: bool,
    sink: Option<&bookclerk_plugin_abi::ExecuteStreamWriter>,
    hints: EnvelopeHints<'_>,
) -> Result<ExecuteReply, DbErr>
where
    F: FnOnce(ExecuteReply) -> Result<Vec<TypedDbStatement>, DbErr>,
{
    if req.statements.is_empty() {
        return Err(DbErr::Custom(
            "executeAtomic statements must be non-empty".into(),
        ));
    }
    reject_nonportable_text(req)?;
    let started = Instant::now();
    let backend = engine.backend();
    let req = req.clone();
    // Host schema batches travel canonical; this adapter edge lowers/splits
    // them for the live backend and collapses the results back to the wire
    // request shape below. Proofs are checked against the wire SQL first.
    // The live catalog is loaded first so a later index-only step types its
    // keys from existing tables instead of emitting a different index.
    let wire = req.clone();
    let mut env = catalog_env_remembered(db, &session).await?;
    let (req, schema_groups) =
        crate::schema_postgres::expand_host_schema_execute_request_grouped_with(
            backend,
            &req,
            Some(&env),
        )
        .map_err(|err| DbErr::Custom(err.to_string()))?;
    let canonical_sqls: Vec<String> = req.statements.iter().map(|s| s.sql.clone()).collect();
    // Binding CREATE/DROP stays canonical on the wire; Postgres adapters
    // lower types/`AUTOINCREMENT` here (not in `lower_canonical_sql`).
    let req =
        crate::schema_postgres::lower_binding_ddl_execute_request_with(backend, &req, Some(&env))
            .map_err(|err| DbErr::Custom(err.to_string()))?;
    let sql_started = Instant::now();
    let mut type_req = req.clone();
    for (stmt, canon) in type_req.statements.iter_mut().zip(canonical_sqls.iter()) {
        stmt.sql = canon.clone();
    }
    let proofs = proofs_after_adapter_expand(&env, &wire, &type_req, stamped, require_stamped)?;
    // Under the test-support begin gate, the batch executor's own transaction is
    // let through while a store-level interactive `begin()` is refused.
    #[cfg(feature = "test-support")]
    let txn = crate::begin_gate::with_batch_in_progress(db.begin()).await?;
    #[cfg(not(feature = "test-support"))]
    let txn = db.begin().await?;
    if is_txn_broken() {
        let _ = txn.rollback().await;
        let fault = take_txn_fault().unwrap_or_else(|| "database begin failed".into());
        return Err(DbErr::Custom(fault));
    }
    if backend == sea_orm::DatabaseBackend::Postgres {
        // A batch that names locks relies on each statement taking a fresh
        // snapshot after the lock (protocol 4), so it runs `READ COMMITTED`
        // even where the role or database defaults to a stricter level.
        if !hints.locks.is_empty() {
            let sql = "SET TRANSACTION ISOLATION LEVEL READ COMMITTED";
            if let Err(err) = txn.execute_raw(Statement::from_string(backend, sql)).await {
                let _ = txn.rollback().await;
                return Err(err);
            }
        }
        if let Some(ms) = remaining_deadline_ms(session.deadline_unix_ms) {
            let sql = format!("SET LOCAL statement_timeout = '{ms}ms'");
            if let Err(err) = txn.execute_raw(Statement::from_string(backend, sql)).await {
                let _ = txn.rollback().await;
                return Err(err);
            }
        }
    }
    // Named locks come before the first statement, so the statements that
    // follow (each with a fresh snapshot under `READ COMMITTED`) see every
    // commit the lock waited for.
    if let Err(err) = crate::locks::acquire_txn_locks(&txn, hints.locks).await {
        let _ = txn.rollback().await;
        let _ = take_txn_fault();
        return Err(err);
    }
    if let Some(sink) = sink {
        // Streamed statements carry wire indices, so a batch the adapter
        // edge expanded (host schema DDL, never a read) cannot stream.
        let head = if req.statements.len() == wire.statements.len()
            && schema_groups.iter().all(|g| *g == 1)
        {
            let count = u32::try_from(wire.statements.len()).unwrap_or(u32::MAX);
            sink.head(&wire.operation_id, count)
                .await
                .map_err(|err| DbErr::Custom(err.to_string()))
        } else {
            Err(DbErr::Custom(
                "a batch the adapter expands cannot stream its results".into(),
            ))
        };
        if let Err(err) = head {
            let _ = txn.rollback().await;
            let _ = take_txn_fault();
            return Err(err);
        }
    }
    let reconcile = guest_hash.is_some();
    let mut statements = Vec::with_capacity(req.statements.len());
    // Guest-typed wrap only: host library plans also SELECT a prior receipt
    // first, and skipping their remaining selectors would break replay.
    let skip_guest_on_prior = then.is_some();
    let mut budget = BatchByteBudget::new(caps);
    // The wire index of each statement the adapter runs: a host schema
    // statement the edge expanded into several keeps its wire index for
    // all of them.
    let wire_index: Vec<usize> = schema_groups
        .iter()
        .enumerate()
        .flat_map(|(wire, group)| std::iter::repeat_n(wire, *group))
        .collect();
    for (idx, stmt) in req.statements.iter().enumerate() {
        if let Err(err) = session.check(AtomicInterruptPhase::BetweenStatements) {
            let _ = txn.rollback().await;
            let _ = take_txn_fault();
            return Err(err);
        }
        let stmt_caps = budget.statement_caps();
        let values: Vec<SeaValue> = stmt.parameters.iter().map(db_value_to_sea).collect();
        let row_cap = effective_row_cap(stmt.max_rows, caps.max_result_rows);
        let canonical = canonical_sqls
            .get(idx)
            .cloned()
            .unwrap_or_else(|| stmt.sql.clone());
        let proof = proofs.get(idx);
        if reconcile {
            if let Some(proof) = proof {
                if let Err(err) =
                    reconcile_physical(&txn, backend, &proof.schema_action, &env).await
                {
                    let _ = txn.rollback().await;
                    let _ = take_txn_fault();
                    return Err(err);
                }
            }
        }
        let sql = if bookclerk_plugin_abi::statement_is_ddl(&canonical) {
            stmt.sql.clone()
        } else {
            let lowered = match crate::lower::lower_canonical_sql_typed_with(
                backend,
                canonical.trim(),
                proof,
                Some(&env),
            )
            .map_err(|err| DbErr::Custom(err.to_string()))
            .and_then(|sql| {
                hints.lower_claim(backend, wire_index.get(idx).copied().unwrap_or(idx), sql)
            }) {
                Ok(sql) => sql,
                Err(err) => {
                    let _ = txn.rollback().await;
                    let _ = take_txn_fault();
                    return Err(err);
                }
            };
            if stmt.kind.wrap_select_limit() {
                cap_query_sql(&lowered, row_cap)
            } else {
                lowered
            }
        };
        let sea_stmt = Statement::from_sql_and_values(backend, &sql, values);
        let mut streamed_here = false;
        let (mut stmt_result, encoded_len) = if stmt.is_execute_many() {
            match run_execute_many(&txn, backend, &sql, stmt, row_cap, stmt_caps, &session).await {
                Ok(ran) => ran,
                Err(err) => {
                    let _ = txn.rollback().await;
                    let _ = take_txn_fault();
                    return Err(budget.rewrite(err));
                }
            }
        } else {
            match stmt.result_selection {
                DbResultSelection::Rows => {
                    if matches!(stmt.kind, DbPlanStatementKind::Execute) {
                        let exec = match txn.execute_raw(sea_stmt).await {
                            Ok(exec) => exec,
                            Err(err) => {
                                let _ = txn.rollback().await;
                                let _ = take_txn_fault();
                                return Err(err);
                            }
                        };
                        let result = StatementResult::from_affected(exec.rows_affected());
                        match reject_statement_result_bytes(&result, stmt_caps.max_result_bytes) {
                            Ok(encoded_len) => (result, encoded_len),
                            Err(err) => {
                                let _ = txn.rollback().await;
                                let _ = take_txn_fault();
                                return Err(budget.rewrite(err));
                            }
                        }
                    } else if let (Some(sink), DbPlanStatementKind::Select) = (sink, stmt.kind) {
                        streamed_here = true;
                        // Each streamed statement is held to the time left, not
                        // a timeout set when the batch began.
                        if let Err(err) = bound_statement_by_deadline(&txn, backend, &session).await
                        {
                            let _ = txn.rollback().await;
                            let _ = take_txn_fault();
                            return Err(err);
                        }
                        let index = u32::try_from(idx).unwrap_or(u32::MAX);
                        match stream_query_statement(
                            &txn,
                            backend,
                            sea_stmt,
                            &sql,
                            &stmt.parameters,
                            stmt.kind.wrap_select_limit(),
                            stmt_caps,
                            row_cap,
                            index,
                            sink,
                            session.deadline_unix_ms,
                        )
                        .await
                        {
                            Ok(streamed) => streamed,
                            Err(err) => {
                                let _ = txn.rollback().await;
                                let _ = take_txn_fault();
                                return Err(budget.rewrite(err));
                            }
                        }
                    } else {
                        let engine_rows = match collect_capped_query_results(
                            &txn,
                            sea_stmt,
                            row_cap,
                            stmt_caps.max_result_bytes,
                        )
                        .await
                        {
                            Ok(rows) => rows,
                            Err(err) => {
                                let _ = txn.rollback().await;
                                let _ = take_txn_fault();
                                return Err(budget.rewrite(err));
                            }
                        };
                        if engine_rows.is_empty()
                            && backend == sea_orm::DatabaseBackend::Postgres
                            && stmt.kind.wrap_select_limit()
                        {
                            if let Err(err) =
                                record_postgres_empty_result_columns(&txn, &sql, &stmt.parameters)
                                    .await
                            {
                                let _ = txn.rollback().await;
                                let _ = take_txn_fault();
                                return Err(err);
                            }
                        }
                        match statement_result_from_query_results(
                            &engine_rows,
                            stmt.kind,
                            stmt_caps,
                            row_cap,
                        ) {
                            Ok(admitted) => admitted,
                            Err(err) => {
                                let _ = txn.rollback().await;
                                let _ = take_txn_fault();
                                return Err(budget.rewrite(err));
                            }
                        }
                    }
                }
                DbResultSelection::AffectedRows | DbResultSelection::Discard => {
                    let exec = match txn.execute_raw(sea_stmt).await {
                        Ok(exec) => exec,
                        Err(err) => {
                            let _ = txn.rollback().await;
                            let _ = take_txn_fault();
                            return Err(err);
                        }
                    };
                    let result = if matches!(stmt.result_selection, DbResultSelection::Discard) {
                        StatementResult::from_affected(0)
                    } else {
                        StatementResult::from_affected(exec.rows_affected())
                    };
                    match reject_statement_result_bytes(&result, stmt_caps.max_result_bytes) {
                        Ok(encoded_len) => (result, encoded_len),
                        Err(err) => {
                            let _ = txn.rollback().await;
                            let _ = take_txn_fault();
                            return Err(budget.rewrite(err));
                        }
                    }
                }
            }
        };
        if let Err(err) = budget.admit(encoded_len) {
            let _ = txn.rollback().await;
            let _ = take_txn_fault();
            return Err(err);
        }
        if let (Some(sink), false) = (sink, streamed_here) {
            // A statement that did not stream row by row still goes out in
            // order, so the reader sees every statement of the batch.
            let index = u32::try_from(idx).unwrap_or(u32::MAX);
            let forwarded = match sink
                .statement(index, &stmt_result.columns, stmt_result.rows_affected)
                .await
            {
                Ok(()) => sink.rows(&stmt_result.rows).await.map(|_| ()),
                Err(err) => Err(err),
            };
            if let Err(err) = forwarded {
                let _ = txn.rollback().await;
                let _ = take_txn_fault();
                return Err(DbErr::Custom(err.to_string()));
            }
            stmt_result.rows.clear();
        }
        if let Err(err) = apply_binding_companions(
            &txn,
            backend,
            &canonical,
            proof
                .map(|p| &p.schema_action)
                .unwrap_or(&SchemaAction::None),
            true,
        )
        .await
        {
            let _ = txn.rollback().await;
            let _ = take_txn_fault();
            return Err(err);
        }
        if let Some(proof) = proof {
            apply_schema_action_to_shared_env(&mut env, &proof.schema_action);
        } else if may_change_schema(&canonical) {
            apply_schema_sql_to_env(Arc::make_mut(&mut env), &canonical);
        }
        statements.push(stmt_result);
        if skip_guest_on_prior
            && crate::guest_receipt::should_skip_remaining_guest_work(
                &statements,
                req.statements.len(),
                guest_hash.as_deref().unwrap_or(""),
            )
        {
            crate::guest_receipt::pad_skipped_guest_results(&mut statements, req.statements.len());
            break;
        }
    }
    let statements =
        crate::schema_postgres::collapse_host_schema_results(&schema_groups, statements);
    if let Some(then) = then {
        let partial = ExecuteReply {
            operation_id: req.operation_id.clone(),
            statements: statements.clone(),
            timing: DbTiming {
                attempt_elapsed_us: u64::try_from(started.elapsed().as_micros())
                    .unwrap_or(u64::MAX),
                db_execution_us: u64::try_from(sql_started.elapsed().as_micros())
                    .unwrap_or(u64::MAX),
                db_timing_source: timing_source.to_string(),
            },
        };
        for (i, stmt) in then(partial)?.into_iter().enumerate() {
            if let Err(err) = reject_nonportable_statement(i, &stmt) {
                let _ = txn.rollback().await;
                let _ = take_txn_fault();
                return Err(err);
            }
            if let Err(err) = session.check(AtomicInterruptPhase::BetweenStatements) {
                let _ = txn.rollback().await;
                let _ = take_txn_fault();
                return Err(err);
            }
            let values: Vec<SeaValue> = stmt.parameters.iter().map(db_value_to_sea).collect();
            let sql = if bookclerk_plugin_abi::statement_is_ddl(&stmt.sql) {
                stmt.sql.clone()
            } else {
                lower_canonical_sql_typed(backend, &stmt.sql, None)
                    .map_err(|err| DbErr::Custom(err.to_string()))?
            };
            let sea_stmt = Statement::from_sql_and_values(backend, &sql, values);
            match txn.execute_raw(sea_stmt).await {
                Ok(_) => {}
                Err(err) => {
                    let _ = txn.rollback().await;
                    let _ = take_txn_fault();
                    return Err(err);
                }
            }
        }
    }
    // Last before COMMIT: the server delivers these only if it commits.
    if let Err(err) =
        crate::notify::publish_commit_notices(&txn, backend, hints.notices, &statements).await
    {
        let _ = txn.rollback().await;
        let _ = take_txn_fault();
        return Err(err);
    }
    if consume_commit_injection() {
        let _ = txn.rollback().await;
        let _ = take_txn_fault();
        return Err(DbErr::Custom(
            "database commit failed: injected commit failure".into(),
        ));
    }
    if let Err(err) = session.check(AtomicInterruptPhase::AroundCommit) {
        let _ = txn.rollback().await;
        let _ = take_txn_fault();
        return Err(err);
    }
    let db_execution_us = u64::try_from(sql_started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let reply = ExecuteReply {
        operation_id: req.operation_id.clone(),
        statements,
        timing: DbTiming {
            attempt_elapsed_us: u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
            db_execution_us,
            db_timing_source: timing_source.to_string(),
        },
    };
    if let Err(err) = reply.validate_positional() {
        let _ = txn.rollback().await;
        let _ = take_txn_fault();
        return Err(DbErr::Custom(err));
    }
    match encoded_execute_reply_bytes(&reply) {
        Ok(bytes) => {
            if caps.max_atomic_result_bytes > 0 {
                let used = bytes.len();
                let cap = usize::try_from(caps.max_atomic_result_bytes).unwrap_or(usize::MAX);
                if used > cap {
                    let _ = txn.rollback().await;
                    let _ = take_txn_fault();
                    let used = u64::try_from(used).unwrap_or(u64::MAX);
                    return Err(DbErr::Custom(
                        LimitExceeded::new(
                            "maxAtomicResultBytes",
                            u64::from(caps.max_atomic_result_bytes),
                            used,
                        )
                        .to_message(),
                    ));
                }
            }
        }
        Err(err) => {
            let _ = txn.rollback().await;
            let _ = take_txn_fault();
            return Err(DbErr::Custom(format!(
                "failed to encode ExecuteReply before COMMIT: {err}"
            )));
        }
    }
    txn.commit().await.map_err(|err| {
        let _ = take_txn_fault();
        DbErr::Custom(format!("database commit failed: {err}"))
    })?;
    if let Some(fault) = take_txn_fault() {
        return Err(DbErr::Custom(fault));
    }
    Ok(reply)
}

#[cfg(test)]
#[path = "typed_schema_revision_tests.rs"]
mod schema_revision_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// A first streamed page of only NULLs leaves an undeclared column
    /// `Unspecified`; the whole result still takes the NULL's tag.
    #[test]
    fn a_null_only_first_page_does_not_fix_the_column_type() {
        let column = || {
            vec![DbColumn {
                name: "n".into(),
                db_type: DbType::Unspecified,
            }]
        };
        let rows = vec![DbRow {
            values: vec![DbValue::Null(DbType::Text)],
        }];
        let mut page = column();
        infer_unspecified_column_types_from_values(&mut page, &rows);
        assert_eq!(page[0].db_type, DbType::Unspecified);
        let mut whole = column();
        infer_unspecified_column_types(&mut whole, &rows);
        assert_eq!(whole[0].db_type, DbType::Text);
        let mut valued = column();
        let with_value = vec![
            rows[0].clone(),
            DbRow {
                values: vec![DbValue::Int64(1)],
            },
        ];
        infer_unspecified_column_types_from_values(&mut valued, &with_value);
        assert_eq!(valued[0].db_type, DbType::Int64);
    }

    #[tokio::test]
    async fn an_empty_postgres_select_is_described_by_a_probe_on_its_own_connection() {
        let (db, log, values) = crate::test_proxy::scripted_with_values(
            sea_orm::DatabaseBackend::Postgres,
            Some(&[
                ("label", sea_orm::Value::String(None)),
                ("n", sea_orm::Value::BigInt(None)),
            ]),
        )
        .await;
        let sql = "SELECT label, n FROM t WHERE n > $1;";
        record_postgres_empty_result_columns(&db, sql, &[DbValue::Int64(1)])
            .await
            .expect("probe");
        assert_eq!(
            *log.lock().unwrap(),
            [postgres_empty_result_probe_sql(sql)],
            "one probe on the connection given, nothing else"
        );
        assert_eq!(
            *values.lock().unwrap(),
            [vec![sea_orm::Value::BigInt(Some(1))]],
            "the probe binds the statement's own values"
        );
        let names: Vec<String> = take_positional_result_columns()
            .expect("columns recorded")
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(names, ["label", "n"]);
        assert_eq!(
            postgres_empty_result_probe_sql(sql),
            "SELECT _bc_probe.* FROM (SELECT 1) AS _bc_one LEFT JOIN (SELECT * FROM \
             (SELECT label, n FROM t WHERE n > $1\n) AS _bc_described LIMIT 0) AS _bc_probe ON TRUE"
        );
    }

    #[tokio::test]
    async fn a_bounded_session_times_each_postgres_statement_to_its_deadline() {
        let (db, log) = crate::test_proxy::scripted(sea_orm::DatabaseBackend::Postgres, None).await;
        let deadline = Some(u64::MAX / 2);
        let plain = AtomicSession::from_deadline(deadline);
        bound_statement_by_deadline(&db, sea_orm::DatabaseBackend::Postgres, &plain)
            .await
            .expect("no-op");
        assert!(log.lock().unwrap().is_empty(), "only when asked");
        let bounded = AtomicSession::from_deadline(deadline).bounding_each_statement();
        bound_statement_by_deadline(&db, sea_orm::DatabaseBackend::Sqlite, &bounded)
            .await
            .expect("no-op");
        assert!(log.lock().unwrap().is_empty(), "PostgreSQL only");
        bound_statement_by_deadline(&db, sea_orm::DatabaseBackend::Postgres, &bounded)
            .await
            .expect("bound");
        let logged = log.lock().unwrap().clone();
        assert_eq!(logged.len(), 1, "{logged:?}");
        assert!(
            logged[0].starts_with("SET LOCAL statement_timeout = '"),
            "{logged:?}"
        );
        let none = AtomicSession::from_deadline(None).bounding_each_statement();
        bound_statement_by_deadline(&db, sea_orm::DatabaseBackend::Postgres, &none)
            .await
            .expect("no deadline, no bound");
        assert_eq!(log.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_trailing_line_comment_cannot_swallow_the_probe() {
        let probe = postgres_empty_result_probe_sql("SELECT 1 AS n -- tail");
        assert!(
            probe.contains("-- tail\n) AS _bc_described"),
            "the comment ends before the wrapper closes: {probe}"
        );
    }

    #[tokio::test]
    async fn a_probe_answered_without_a_row_fails() {
        let (db, _log) =
            crate::test_proxy::scripted(sea_orm::DatabaseBackend::Postgres, None).await;
        let err = record_postgres_empty_result_columns(&db, "SELECT 1 AS n", &[])
            .await
            .expect_err("a probe always answers one row");
        assert!(err.to_string().contains("without a row"), "{err}");
    }

    /// The cells of one Postgres key row, read by column name as
    /// [`postgres_key_from_cells`] reads them.
    fn key_row(
        unit: &'static str,
        revision: &'static str,
        physical: &'static str,
    ) -> impl Fn(&str) -> String {
        let cells = [
            ("db_unit", unit),
            ("revision", revision),
            ("physical_digest", physical),
            ("catalog_digest", "c"),
            ("ledger_digest", "l"),
        ];
        move |name: &str| {
            let found = cells.iter().find(|(column, _)| *column == name);
            found.map_or_else(String::new, |(_, value)| (*value).to_string())
        }
    }

    /// A [`SnapshotKey`] for the `postgres:local:/db/public` unit; a key
    /// written `rev:<token>` is a [`PartKey::Revision`].
    fn key(catalog: &str, physical: Option<&str>, revision: RevisionState) -> Option<SnapshotKey> {
        let part = |key: &str| match key.strip_prefix("rev:") {
            Some(token) => PartKey::Revision(token.to_string()),
            None => PartKey::Content(key.to_string()),
        };
        Some(SnapshotKey {
            unit: "postgres:local:/db/public".into(),
            catalog: part(catalog),
            physical: physical.map(part),
            revision,
        })
    }

    /// Key row flags: catalog `watched`, event trigger `installed`.
    fn flags(watched: bool, installed: bool) -> KeyFlags {
        KeyFlags {
            watched,
            installed,
            changed: false,
        }
    }

    #[test]
    fn a_postgres_digest_key_needs_every_cell() {
        let unit = "postgres:local:/db/public";
        let absent = RevisionState::Absent;
        assert_eq!(
            postgres_key_from_cells(key_row(unit, "", "p"), flags(false, false), true),
            key("c:l", Some("p"), absent)
        );
        assert_eq!(
            postgres_key_from_cells(key_row(unit, "", ""), flags(false, false), false),
            key("c:l", None, absent),
            "a catalog key does not need the column digest"
        );
        assert_eq!(
            postgres_key_from_cells(key_row("", "", "p"), flags(false, false), true),
            None
        );
        assert_eq!(
            postgres_key_from_cells(key_row(unit, "", ""), flags(false, false), true),
            None
        );
        assert_eq!(
            postgres_key_from_cells(key_row(unit, "", "p"), flags(true, true), true),
            key("c:l", Some("p"), RevisionState::Idle),
            "an event trigger out of force keys nothing"
        );
    }

    #[test]
    fn a_shared_snapshot_is_copied_only_when_a_statement_changes_it() {
        let mut fresh = SqlTypeEnv::new();
        apply_schema_sql_to_env(&mut fresh, "CREATE TABLE books (id INTEGER NOT NULL)");
        assert!(fresh.has_table("books"));
        let remembered = Arc::new(fresh);
        let mut env = Arc::clone(&remembered);

        apply_schema_action_to_shared_env(&mut env, &SchemaAction::None);
        assert!(
            Arc::ptr_eq(&env, &remembered),
            "a plain statement copies nothing"
        );

        apply_schema_action_to_shared_env(
            &mut env,
            &SchemaAction::Drop {
                table: "books".to_owned(),
            },
        );
        assert!(
            !Arc::ptr_eq(&env, &remembered),
            "a drop copies the snapshot"
        );
        assert!(!env.has_table("books"));
        assert!(
            remembered.has_table("books"),
            "the remembered snapshot is untouched"
        );

        assert!(may_change_schema("  create table t (id INTEGER)"));
        assert!(may_change_schema("DROP TABLE t"));
        assert!(may_change_schema("ALTER TABLE t RENAME TO u"));
        assert!(!may_change_schema("SELECT 1"));
        assert!(!may_change_schema("CREATED"));
        assert!(!may_change_schema(""));
    }

    #[test]
    fn a_postgres_revision_keys_what_it_covers() {
        let unit = "postgres:local:/db/public";
        let in_force = RevisionState::InForce;
        assert_eq!(
            postgres_key_from_cells(key_row(unit, "t1", ""), flags(true, true), true),
            key("rev:t1", Some("rev:t1"), in_force)
        );
        assert_eq!(
            postgres_key_from_cells(key_row(unit, "t1", ""), flags(false, true), true),
            key("c:l", Some("rev:t1"), in_force),
            "unwatched catalog tables keep their digests"
        );
        assert_eq!(
            postgres_key_from_cells(key_row(unit, "t1", ""), flags(true, true), false),
            key("rev:t1", None, in_force)
        );
        let changed = KeyFlags {
            changed: true,
            ..flags(true, true)
        };
        assert_eq!(
            postgres_key_from_cells(key_row(unit, "", ""), changed, true),
            None,
            "a transaction that changed the schema reads no key"
        );
        assert_eq!(PartKey::Revision("t1".into()).to_string(), "rev:t1");
        assert_eq!(PartKey::Content("c:l".into()).to_string(), "c:l");
    }

    #[test]
    fn catalog_page_sql_rewrites_placeholders_for_postgres() {
        let sql = format!(
            "SELECT table_name FROM {SQL_CATALOG_TABLE} \
             WHERE table_name > ? OR (table_name = ? AND ordinal > ?)"
        );
        let pg = lower_canonical_sql(sea_orm::DatabaseBackend::Postgres, &sql);
        assert!(
            pg.contains("$1") && pg.contains("$2") && pg.contains("$3"),
            "postgres catalog page SQL must not keep SQLite `?` (jsonb operator): {pg}"
        );
        assert!(
            !pg.contains('?'),
            "leftover `?` is a jsonb operator on postgres: {pg}"
        );
        let sqlite = lower_canonical_sql(sea_orm::DatabaseBackend::Sqlite, &sql);
        assert!(
            sqlite.contains('?'),
            "sqlite catalog page SQL keeps `?`: {sqlite}"
        );
    }

    #[test]
    fn batch_budget_clamps_each_statement_to_the_remaining_whole_batch_bytes() {
        // Standalone sizes carry 16 framing bytes the embedded copy does not.
        let caps = ExecCaps {
            max_result_rows: 0,
            max_result_bytes: 96,
            max_cell_bytes: 0,
            max_atomic_result_bytes: 100,
        };
        let mut budget = BatchByteBudget::new(caps);
        assert_eq!(budget.statement_caps().max_result_bytes, 96);
        budget.admit(66).expect("first statement fits (adds 50)");
        assert_eq!(
            budget.statement_caps().max_result_bytes,
            66,
            "50 remaining plus the standalone framing"
        );
        budget
            .admit(66)
            .expect("second statement exactly fills the budget");
        assert_eq!(
            budget.statement_caps().max_result_bytes,
            16,
            "an exhausted budget leaves only the framing allowance instead of lifting the cap"
        );
        let err = budget.admit(17).expect_err("over the whole-batch budget");
        let limit = LimitExceeded::from_message(&err.to_string()).expect("typed limit");
        assert_eq!(limit.limit, "maxAtomicResultBytes");
        assert_eq!((limit.cap, limit.used), (100, 101));

        let unlimited_statement = BatchByteBudget::new(ExecCaps {
            max_result_bytes: 0,
            ..caps
        });
        assert_eq!(unlimited_statement.statement_caps().max_result_bytes, 116);
        let mut unlimited_batch = BatchByteBudget::new(ExecCaps {
            max_atomic_result_bytes: 0,
            ..caps
        });
        assert_eq!(unlimited_batch.statement_caps().max_result_bytes, 96);
        unlimited_batch
            .admit(usize::MAX)
            .expect("no whole-batch cap to exceed");
    }

    #[test]
    fn batch_budget_names_the_whole_batch_limit_only_when_it_was_the_binding_cap() {
        let caps = ExecCaps {
            max_result_rows: 0,
            max_result_bytes: 64,
            max_cell_bytes: 0,
            max_atomic_result_bytes: 100,
        };
        let mut budget = BatchByteBudget::new(caps);
        let per_statement =
            DbErr::Custom(LimitExceeded::new("maxResultBytes", 64, 70).to_message());
        assert_eq!(
            budget.rewrite(per_statement.clone()).to_string(),
            per_statement.to_string(),
            "the negotiated per-statement cap bound this statement"
        );
        budget.admit(76).expect("fits (adds 60)");
        assert_eq!(budget.statement_caps().max_result_bytes, 56);
        let clamped = DbErr::Custom(LimitExceeded::new("maxResultBytes", 56, 61).to_message());
        let limit =
            LimitExceeded::from_message(&budget.rewrite(clamped).to_string()).expect("typed limit");
        assert_eq!(limit.limit, "maxAtomicResultBytes");
        assert_eq!(
            (limit.cap, limit.used),
            (100, 105),
            "60 admitted plus the 45 bytes the rejected statement would add"
        );
        let other_cap = DbErr::Custom(LimitExceeded::new("maxResultBytes", 64, 70).to_message());
        assert_eq!(
            budget.rewrite(other_cap.clone()).to_string(),
            other_cap.to_string(),
            "a cap the budget did not set passes through"
        );
        let rows = DbErr::Custom(LimitExceeded::new("maxResultRows", 10, 11).to_message());
        assert_eq!(budget.rewrite(rows.clone()).to_string(), rows.to_string());
        let plain = DbErr::Custom("boom".into());
        assert_eq!(budget.rewrite(plain.clone()).to_string(), plain.to_string());
    }

    /// Standalone encodings of the statement results in `statements`.
    fn standalone_sizes(statements: &[StatementResult]) -> Vec<usize> {
        statements
            .iter()
            .map(|stmt| encoded_statement_result_bytes(stmt).expect("encodes").len())
            .collect()
    }

    /// Encoded size of an `ExecuteReply` carrying `statements`.
    fn reply_size(statements: &[StatementResult]) -> usize {
        encoded_execute_reply_bytes(&ExecuteReply {
            operation_id: "budget".into(),
            statements: statements.to_vec(),
            timing: DbTiming::default(),
        })
        .expect("encodes")
        .len()
    }

    /// A one-row, one-column TEXT result whose cell is `len` bytes long.
    fn text_result(len: usize) -> StatementResult {
        StatementResult::from_rows(
            vec![DbColumn {
                name: "body".into(),
                db_type: DbType::Text,
            }],
            vec![DbRow {
                values: vec![DbValue::Text("x".repeat(len))],
            }],
        )
        .expect("one column, one cell")
    }

    #[test]
    fn a_statement_result_embeds_without_its_standalone_framing() {
        let affected = StatementResult::from_affected(7);
        let one_row = text_result(1000);
        let two_rows = StatementResult::from_rows(
            vec![DbColumn {
                name: "n".into(),
                db_type: DbType::Int64,
            }],
            vec![
                DbRow {
                    values: vec![DbValue::Int64(1)],
                },
                DbRow {
                    values: vec![DbValue::Null(DbType::Int64)],
                },
            ],
        )
        .expect("one column, two rows");
        let mut statements = vec![affected];
        for next in [one_row, two_rows, StatementResult::from_affected(0)] {
            let before = reply_size(&statements);
            statements.push(next);
            let after = reply_size(&statements);
            let standalone = standalone_sizes(&statements)[statements.len() - 1];
            assert_eq!(
                after - before,
                BatchByteBudget::embedded_len(standalone),
                "statement {} adds its standalone size less the framing",
                statements.len()
            );
        }
    }

    #[test]
    fn batch_budget_admits_a_batch_whose_encoded_reply_fits() {
        // 99 affected-row results and one 257 000-byte text result encode
        // under a 256 KiB reply; their standalone sizes alone would not.
        let cap = 256 * 1024;
        let mut statements: Vec<StatementResult> =
            (0..99).map(StatementResult::from_affected).collect();
        statements.push(text_result(257_000));
        let sizes = standalone_sizes(&statements);
        assert!(reply_size(&statements) <= cap, "the oracle reply fits");
        assert!(
            sizes.iter().sum::<usize>() > cap,
            "standalone sizes overcount the reply"
        );
        let caps = ExecCaps {
            max_result_rows: 0,
            max_result_bytes: u32::try_from(cap).expect("fits u32"),
            max_cell_bytes: 0,
            max_atomic_result_bytes: u32::try_from(cap).expect("fits u32"),
        };
        let mut budget = BatchByteBudget::new(caps);
        for (stmt, size) in statements.iter().zip(&sizes) {
            let encoded_len =
                reject_statement_result_bytes(stmt, budget.statement_caps().max_result_bytes)
                    .expect("each statement fits its clamped cap");
            assert_eq!(encoded_len, *size);
            budget
                .admit(encoded_len)
                .expect("the batch fits its budget");
        }
        assert!(budget.used <= cap);
    }

    #[test]
    fn text_starting_with_b64_stays_text() {
        let v = db_value_to_sea(&DbValue::Text("b64:AAAA".into()));
        match v {
            SeaValue::String(Some(s)) => assert_eq!(&*s, "b64:AAAA"),
            other => panic!("expected String, got {other:?}"),
        }
    }

    #[test]
    fn bytes_stay_bytes() {
        let v = db_value_to_sea(&DbValue::Bytes(vec![0, 1, 2]));
        match v {
            SeaValue::Bytes(Some(b)) => assert_eq!(&*b, &[0, 1, 2]),
            other => panic!("expected Bytes, got {other:?}"),
        }
    }

    #[test]
    fn reject_duplicate_column_names_fails_closed() {
        let cols = [
            DbColumn {
                name: "n".into(),
                db_type: DbType::Int64,
            },
            DbColumn {
                name: "n".into(),
                db_type: DbType::Int64,
            },
        ];
        assert!(reject_duplicate_column_names(&cols).is_err());
    }

    #[test]
    fn postgres_anonymous_column_names_are_uniquified() {
        let mut cols = vec![
            DbColumn {
                name: "?column?".into(),
                db_type: DbType::Int64,
            },
            DbColumn {
                name: "?column?".into(),
                db_type: DbType::Int64,
            },
        ];
        uniquify_postgres_anonymous_columns(&mut cols);
        reject_duplicate_column_names(&cols).expect("anonymous postgres names");
        assert_eq!(cols[0].name, "_bc_anon_0");
        assert_eq!(cols[1].name, "_bc_anon_1");

        let mut one = vec![DbColumn {
            name: "?column?".into(),
            db_type: DbType::Int64,
        }];
        uniquify_postgres_anonymous_columns(&mut one);
        assert_eq!(one[0].name, "?column?");

        let mut user = vec![
            DbColumn {
                name: "x".into(),
                db_type: DbType::Int64,
            },
            DbColumn {
                name: "x".into(),
                db_type: DbType::Int64,
            },
        ];
        uniquify_postgres_anonymous_columns(&mut user);
        assert_eq!(user[0].name, "x");
        assert!(reject_duplicate_column_names(&user).is_err());
    }

    #[test]
    fn typed_nulls_use_matching_sea_variants() {
        assert!(matches!(
            db_value_to_sea(&DbValue::Null(DbType::Bytes)),
            SeaValue::Bytes(None)
        ));
        assert!(matches!(
            db_value_to_sea(&DbValue::Null(DbType::Int64)),
            SeaValue::BigInt(None)
        ));
        assert!(matches!(
            db_value_to_sea(&DbValue::Null(DbType::Bool)),
            SeaValue::Bool(None)
        ));
        assert!(matches!(
            db_value_to_sea(&DbValue::Null(DbType::Float64)),
            SeaValue::Double(None)
        ));
        assert!(matches!(
            db_value_to_sea(&DbValue::Null(DbType::Text)),
            SeaValue::String(None)
        ));
    }

    #[test]
    fn typed_null_inherits_declared_column_type() {
        let col = DbColumn {
            name: "x".into(),
            db_type: DbType::Int64,
        };
        let v = db_value_for_column(&SeaValue::Bytes(None), &col).unwrap();
        assert!(matches!(v, DbValue::Null(DbType::Int64)));
    }

    #[test]
    fn postgres_type_names_map_onto_universal_db_type() {
        assert_eq!(db_type_from_pg_type_name("INT4"), DbType::Int64);
        assert_eq!(db_type_from_pg_type_name("INT8"), DbType::Int64);
        assert_eq!(db_type_from_pg_type_name("TEXT"), DbType::Text);
        assert_eq!(db_type_from_pg_type_name("BYTEA"), DbType::Bytes);
        assert_eq!(db_type_from_pg_type_name("BOOL"), DbType::Bool);
        assert_eq!(db_type_from_pg_type_name("FLOAT8"), DbType::Float64);
        assert_eq!(db_type_from_pg_type_name("INTERVAL"), DbType::Unspecified);
        assert_eq!(db_type_from_pg_type_name("NUMERIC"), DbType::Unspecified);
    }

    #[test]
    fn pragma_eponymous_selects_skip_catalog_typecheck() {
        let req = ExecuteRequest {
            operation_id: "pragma".into(),
            request_hash: String::new(),
            deadline_unix_ms: 0,
            statements: vec![TypedDbStatement {
                sql: "SELECT name, type FROM pragma_table_info('books')".into(),
                parameters: Vec::new(),
                kind: DbPlanStatementKind::Select,
                max_rows: 0,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
        };
        let proofs = proofs_for_host_plan(&req, &SqlTypeEnv::new())
            .expect("pragma eponymous SELECT is host-private");
        assert_eq!(proofs.len(), 1);
    }

    #[test]
    fn host_schema_pack_create_receipts_then_version_markers() {
        let req = ExecuteRequest {
            operation_id: "schema-v1".into(),
            request_hash: String::new(),
            deadline_unix_ms: 0,
            statements: vec![
                TypedDbStatement {
                    sql: "CREATE TABLE IF NOT EXISTS bookclerk_receipts (\
                         operation_id TEXT PRIMARY KEY NOT NULL, operation_kind TEXT NOT NULL, \
                         request_hash TEXT NOT NULL, status TEXT NOT NULL, payload TEXT, \
                         created_at TEXT NOT NULL, expires_at TEXT NOT NULL, consume_key TEXT UNIQUE)"
                        .into(),
                    parameters: Vec::new(),
                    kind: DbPlanStatementKind::Execute,
                    max_rows: 0,
                    result_selection: DbResultSelection::AffectedRows,
                    parameter_sets: Vec::new(),
                },
                TypedDbStatement {
                    sql: "CREATE TABLE IF NOT EXISTS bookclerk_schema_migrations (\
                         version INTEGER PRIMARY KEY NOT NULL, checksum TEXT NOT NULL, \
                         app_version TEXT NOT NULL, applied_at TEXT NOT NULL)"
                        .into(),
                    parameters: Vec::new(),
                    kind: DbPlanStatementKind::Execute,
                    max_rows: 0,
                    result_selection: DbResultSelection::AffectedRows,
                    parameter_sets: Vec::new(),
                },
                TypedDbStatement {
                    sql: "PRAGMA user_version = 1".into(),
                    parameters: Vec::new(),
                    kind: DbPlanStatementKind::Execute,
                    max_rows: 0,
                    result_selection: DbResultSelection::AffectedRows,
                    parameter_sets: Vec::new(),
                },
                TypedDbStatement {
                    sql: "INSERT INTO bookclerk_schema_migrations (version, checksum, app_version, applied_at) \
                         VALUES (1, 'abc', '0.1.0', '2026-01-01T00:00:00Z')"
                        .into(),
                    parameters: Vec::new(),
                    kind: DbPlanStatementKind::Execute,
                    max_rows: 0,
                    result_selection: DbResultSelection::AffectedRows,
                    parameter_sets: Vec::new(),
                },
            ],
        };
        let proofs = proofs_for_host_plan(&req, &SqlTypeEnv::new())
            .expect("mixed host schema DDL + markers typecheck");
        assert_eq!(proofs.len(), 4);
    }

    /// One statement for the prepared-catalog test.
    fn host_stmt(sql: &str, kind: DbPlanStatementKind) -> TypedDbStatement {
        TypedDbStatement {
            sql: sql.into(),
            parameters: Vec::new(),
            kind,
            max_rows: 0,
            result_selection: if kind == DbPlanStatementKind::Select {
                DbResultSelection::Rows
            } else {
                DbResultSelection::AffectedRows
            },
            parameter_sets: Vec::new(),
        }
    }

    #[test]
    fn a_prepared_catalog_stamps_like_the_plain_one_and_keeps_no_request_ddl() {
        let catalog = bookclerk_plugin_abi::sql_type_env_from_canonical_ddl(
            "CREATE TABLE notes (id TEXT PRIMARY KEY NOT NULL, body TEXT)",
        );
        let prepared = StampCatalog::new(&catalog);
        let read = ExecuteRequest {
            operation_id: "read".into(),
            request_hash: String::new(),
            deadline_unix_ms: 0,
            statements: vec![host_stmt(
                "SELECT id, body FROM notes",
                DbPlanStatementKind::Select,
            )],
        };
        assert_eq!(
            stamp_host_proofs_with(&read, &prepared).expect("prepared"),
            stamp_host_proofs(&read, &catalog).expect("plain"),
        );

        // A table created inside a request types that request's later
        // statements, and nothing after it.
        let create_then_read = ExecuteRequest {
            statements: vec![
                host_stmt(
                    "CREATE TABLE drafts (id TEXT PRIMARY KEY NOT NULL)",
                    DbPlanStatementKind::Execute,
                ),
                host_stmt("SELECT id FROM drafts", DbPlanStatementKind::Select),
            ],
            ..read.clone()
        };
        stamp_host_proofs_with(&create_then_read, &prepared).expect("same-request DDL types");
        let later = ExecuteRequest {
            statements: vec![host_stmt(
                "SELECT id FROM drafts",
                DbPlanStatementKind::Select,
            )],
            ..read
        };
        assert!(stamp_host_proofs_with(&later, &prepared).is_err());
        assert_eq!(prepared, StampCatalog::new(&catalog));
    }

    #[test]
    fn stamped_proofs_fail_closed_on_hash_mismatch() {
        let req = ExecuteRequest {
            operation_id: "mismatch".into(),
            request_hash: String::new(),
            deadline_unix_ms: 0,
            statements: vec![TypedDbStatement {
                sql: "SELECT 1".into(),
                parameters: Vec::new(),
                kind: DbPlanStatementKind::Select,
                max_rows: 1,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
        };
        let proof = ResolvedStatement::bound_empty("SELECT 2");
        let err = proofs_for_request(&SqlTypeEnv::new(), &req, &[proof], true)
            .expect_err("hash mismatch must fail closed");
        assert!(err.to_string().contains("not bound"), "{err}");
    }

    #[test]
    fn leftover_canonical_stamp_desugars_before_transport() {
        let env = SqlTypeEnv::new();
        let req = ExecuteRequest {
            operation_id: "leftover-sql".into(),
            request_hash: String::new(),
            deadline_unix_ms: 0,
            statements: vec![TypedDbStatement {
                sql: "SELECT 1 / 2 AS n ORDER BY n".into(),
                parameters: vec![],
                kind: DbPlanStatementKind::Select,
                max_rows: 8,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
        };
        let envelope = stamp_adapter_execute(req, &env).expect("stamp leftover");
        let sql = &envelope.request.statements[0].sql;
        assert!(
            sql.contains("NULLIF"),
            "leftover must desugar division: {sql}"
        );
        assert!(
            sql.contains("NULLS"),
            "leftover must desugar ORDER BY: {sql}"
        );
    }

    #[test]
    fn leftover_canonical_query_stamp_desugars_before_transport() {
        let env = SqlTypeEnv::new();
        let req = ExecuteRequest {
            operation_id: "leftover-sql".into(),
            request_hash: String::new(),
            deadline_unix_ms: 0,
            statements: vec![TypedDbStatement {
                sql: "SELECT 1 AS n ORDER BY n".into(),
                parameters: vec![],
                kind: DbPlanStatementKind::Select,
                max_rows: 0,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
        };
        let envelope = stamp_adapter_execute(req, &env).expect("stamp leftover query");
        let sql = &envelope.request.statements[0].sql;
        assert!(
            sql.contains("NULLS FIRST"),
            "leftover query must desugar ORDER BY: {sql}"
        );
        assert!(
            !sql.contains('$'),
            "canonical leftover must not postgres-lower: {sql}"
        );
    }
}
