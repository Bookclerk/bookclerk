//! Plugin-owned binding migrations: opaque IDs, exact-prefix history, suffix apply.
//!
//! The plugin registers a complete ordered sequence at startup. Bookclerk
//! assigns no semantic meaning to plugin-chosen IDs. Durable
//! [`PLUGIN_MIGRATIONS_TABLE`] rows are a host-private journal; `ordinal` is
//! storage order only.

use std::collections::HashSet;
use std::time::Duration;

use bookclerk_plugin_abi::{
    apply_schema_sql_to_env, authorize_guest_sql_policy, canonical_statements_checksum,
    require_plugin_migration_registration, validate_guest_execute_request_for_policy,
    DbPlanStatementKind, DbResultSelection, DbValue, ExecuteReply, ExecuteRequest, GuestSqlPolicy,
    PluginMigration, PluginMigrationOp, SqlTypeEnv, TypedDbStatement, MAX_LIST_PAGE,
    MAX_PLUGIN_MIGRATION_ID_BYTES, PLUGIN_MIGRATIONS_TABLE,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, StreamTrait};

use super::plan::sql_string_literal;
use super::prove_plan_sql_op;
use crate::error::{LibraryError, Result};
use crate::sql_plan::execute_typed_on_binding;

/// Timing label for plugin journal apply (not an adapter identity).
const PLUGIN_TXN_TIMING: &str = "plugin_migrate_txn";

/// Bounded retries for **one** expected plugin migration apply unit.
///
/// Independent of how many migrations are registered. A fresh binding may
/// apply the complete registration; this only caps retries of a single
/// expected `(ordinal, id, checksum)` while durable history is unchanged.
pub const MAX_PLUGIN_MIGRATION_APPLY_ATTEMPTS: usize = 8;

/// Per-binding serialization slot for plugin migration apply.
pub const PLUGIN_MIGRATION_SLOT_KEY: &str = "bookclerk_plugin_migrations";

/// Proven, ordered plugin migration sequence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginMigrationSequence {
    /// Registration-order migrations with checksums.
    pub migrations: Vec<ProvenPluginMigration>,
}

/// One proven registered migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvenPluginMigration {
    /// Opaque plugin-chosen identity.
    pub id: String,
    /// Ordered operations.
    pub operations: Vec<PluginMigrationOp>,
    /// Deterministic checksum of `(id, classified ops)`.
    pub checksum: String,
}

/// One durable host-private journal row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginJournalEntry {
    /// Host-private storage position (`0..n-1`). Not a plugin version.
    pub ordinal: i64,
    /// Opaque plugin-chosen identity.
    pub migration_id: String,
    /// Checksum recorded when this row was applied.
    pub checksum: String,
}

/// Ordered durable plugin migration history.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PluginMigrationHistory {
    /// Journal rows in ordinal order.
    pub entries: Vec<PluginJournalEntry>,
}

impl PluginMigrationHistory {
    /// SHA-256 digest of the complete ordered `(migration_id, checksum)` list.
    #[must_use]
    pub fn digest(&self) -> String {
        plugin_history_digest(&self.entries)
    }

    /// Number of applied journal rows.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when no plugin migrations have been applied.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Operator-facing history label (`history@{n}+{digest}`).
    #[must_use]
    pub fn display(&self) -> String {
        format!("history@{}+{}", self.len(), self.digest())
    }
}

/// SHA-256 of ordered `(migration_id, checksum)` pairs.
#[must_use]
pub fn plugin_history_digest(entries: &[PluginJournalEntry]) -> String {
    let parts: Vec<String> = entries
        .iter()
        .map(|e| format!("{}\n{}", e.migration_id, e.checksum))
        .collect();
    let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
    canonical_statements_checksum(&refs)
}

/// Checksum of one registered migration (id + classified SQL).
#[must_use]
pub fn plugin_migration_checksum(id: &str, operations: &[PluginMigrationOp]) -> String {
    let mut parts = vec![format!("id:{id}")];
    for op in operations {
        let tag = if op.is_schema() { "schema" } else { "data" };
        parts.push(format!("{tag}:{}", op.sql()));
    }
    let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
    canonical_statements_checksum(&refs)
}

/// Proves a complete registration with one evolving [`SqlTypeEnv`].
///
/// Schema operations update the environment. Data operations typecheck against
/// the current environment. The environment is not reset between migrations.
///
/// # Errors
///
/// Returns when resource limits are exceeded, an id is invalid, ids repeat,
/// an operation is empty/malformed, or BookclerkSQL proof fails.
/// Transport/resource validation is
/// [`bookclerk_plugin_abi::require_plugin_migration_registration`];
/// this function is the authoritative semantic proof afterward.
pub fn prove_plugin_migration_sequence(
    migrations: Vec<PluginMigration>,
) -> Result<PluginMigrationSequence> {
    require_plugin_migration_registration(&migrations)
        .map_err(|err| LibraryError::Schema(err.to_string()))?;
    let mut seen = HashSet::new();
    let mut env = SqlTypeEnv::new();
    let mut proven = Vec::with_capacity(migrations.len());
    let mut op_index = 0usize;
    for migration in migrations {
        let id = validate_plugin_migration_id(&migration.id)?;
        if !seen.insert(id.clone()) {
            return Err(LibraryError::Schema(format!(
                "plugin migration id `{id}` is registered more than once"
            )));
        }
        if migration.operations.is_empty() {
            return Err(LibraryError::Schema(format!(
                "plugin migration `{id}` has no operations"
            )));
        }
        for op in &migration.operations {
            prove_plugin_migration_op(op_index, op, &mut env)?;
            op_index += 1;
        }
        let checksum = plugin_migration_checksum(&id, &migration.operations);
        proven.push(ProvenPluginMigration {
            id,
            operations: migration.operations,
            checksum,
        });
    }
    Ok(PluginMigrationSequence { migrations: proven })
}

/// Binding catalog after host bootstrap plus schema ops from the first `applied`
/// registered migrations.
///
/// Plugin apply stamps journal DML and suffix data ops against this evolving
/// environment. `applied` is the durable prefix length (host-private ordinal
/// count), not a plugin version.
#[must_use]
pub fn plugin_binding_type_env(registered: &PluginMigrationSequence, applied: usize) -> SqlTypeEnv {
    let mut env = super::binding_bootstrap_type_env();
    for migration in registered.migrations.iter().take(applied) {
        for op in &migration.operations {
            if op.is_schema() {
                apply_schema_sql_to_env(&mut env, op.sql());
            }
        }
    }
    env
}

/// Proves one registered op: packing, kind, evolving type env, guest grammar,
/// and binding-migration authorization (reserved journal/bookkeeping denied).
fn prove_plugin_migration_op(
    index: usize,
    op: &PluginMigrationOp,
    env: &mut SqlTypeEnv,
) -> Result<()> {
    prove_plan_sql_op(index, op.sql(), op.is_schema(), env)?;
    let req = ExecuteRequest {
        operation_id: format!("prove-plugin-migration-op-{index}"),
        request_hash: String::new(),
        deadline_unix_ms: 0,
        statements: vec![TypedDbStatement {
            sql: op.sql().to_string(),
            parameters: Vec::new(),
            kind: DbPlanStatementKind::Execute,
            max_rows: 0,
            result_selection: DbResultSelection::Discard,
            parameter_sets: Vec::new(),
        }],
    };
    let policy = GuestSqlPolicy::binding_migration().with_sql_types(env.clone());
    validate_guest_execute_request_for_policy(&req, &policy)
        .map_err(|err| LibraryError::Schema(format!("plugin migration op {index}: {err}")))?;
    authorize_guest_sql_policy(&req, &policy)
        .map_err(|err| LibraryError::Schema(format!("plugin migration op {index}: {err}")))?;
    Ok(())
}

/// Validates an opaque plugin-chosen migration id.
///
/// # Errors
///
/// Returns when the id is empty, padded, too long, or contains U+0000.
pub fn validate_plugin_migration_id(id: &str) -> Result<String> {
    if id != id.trim() {
        return Err(LibraryError::Schema(
            "plugin migration id must not have leading or trailing whitespace".into(),
        ));
    }
    if id.is_empty() {
        return Err(LibraryError::Schema(
            "plugin migration id must not be empty".into(),
        ));
    }
    if id.len() > MAX_PLUGIN_MIGRATION_ID_BYTES {
        return Err(LibraryError::Schema(format!(
            "plugin migration id is {} bytes; maximum is {MAX_PLUGIN_MIGRATION_ID_BYTES}",
            id.len()
        )));
    }
    if id.contains('\0') {
        return Err(LibraryError::Schema(
            "plugin migration id must not contain U+0000".into(),
        ));
    }
    Ok(id.to_string())
}

/// Fail closed unless durable history is an exact prefix of `registered`.
///
/// # Errors
///
/// Returns when an applied id/checksum/order does not match, or durable history
/// is longer than the current registration (older/incompatible plugin).
pub fn require_history_prefix(
    history: &PluginMigrationHistory,
    registered: &PluginMigrationSequence,
) -> Result<()> {
    if history.len() > registered.migrations.len() {
        return Err(LibraryError::Schema(format!(
            "plugin migration journal has {} applied migrations, longer than the \
             current registration ({}); the installed plugin is older or incompatible",
            history.len(),
            registered.migrations.len()
        )));
    }
    for (i, entry) in history.entries.iter().enumerate() {
        if entry.ordinal != i64::try_from(i).unwrap_or(i64::MAX) {
            return Err(LibraryError::Schema(format!(
                "plugin migration journal ordinal {} is not contiguous at position {i}",
                entry.ordinal
            )));
        }
        let expected = &registered.migrations[i];
        if entry.migration_id != expected.id {
            return Err(LibraryError::Schema(format!(
                "plugin migration journal position {i} id `{}` does not match \
                 registration `{}` (edited, renamed, or reordered)",
                entry.migration_id, expected.id
            )));
        }
        if entry.checksum != expected.checksum {
            return Err(LibraryError::Schema(format!(
                "plugin migration journal position {i} id `{}` checksum {} does not \
                 match registration {} (applied migration was edited)",
                entry.migration_id, entry.checksum, expected.checksum
            )));
        }
    }
    Ok(())
}

/// Pending registered migrations after the durable prefix.
///
/// # Errors
///
/// Returns [`require_history_prefix`] errors.
pub fn pending_plugin_suffix<'a>(
    history: &PluginMigrationHistory,
    registered: &'a PluginMigrationSequence,
) -> Result<&'a [ProvenPluginMigration]> {
    require_history_prefix(history, registered)?;
    Ok(&registered.migrations[history.len()..])
}

/// Next registered migration after a verified durable prefix, if any.
///
/// Uses [`require_history_prefix`] then indexes `registered[history.len()]`
/// rather than rebuilding the pending suffix vector.
///
/// # Errors
///
/// Returns [`require_history_prefix`] errors.
pub fn next_pending_plugin_migration<'a>(
    history: &PluginMigrationHistory,
    registered: &'a PluginMigrationSequence,
) -> Result<Option<(usize, &'a ProvenPluginMigration)>> {
    require_history_prefix(history, registered)?;
    let ordinal = history.len();
    Ok(registered
        .migrations
        .get(ordinal)
        .map(|migration| (ordinal, migration)))
}

/// True when a binding session's captured history digest still matches durable history.
///
/// # Errors
///
/// Returns when the digest differs (peer advanced or rewritten history).
pub fn plugin_history_session_matches(
    expected_digest: &str,
    observed: &PluginMigrationHistory,
) -> Result<()> {
    let found = observed.digest();
    if expected_digest == found {
        return Ok(());
    }
    Err(LibraryError::Schema(format!(
        "plugin migration history advanced under this session (expected {expected_digest}, \
         found {found}); reopen the binding"
    )))
}

/// Typed SELECT used by RPC hosts to read the plugin migration journal.
#[must_use]
pub fn plugin_journal_select_request(
    operation_id: impl Into<String>,
    deadline_unix_ms: u64,
) -> ExecuteRequest {
    ExecuteRequest {
        operation_id: operation_id.into(),
        request_hash: String::new(),
        deadline_unix_ms,
        statements: vec![TypedDbStatement {
            sql: format!(
                "SELECT ordinal, migration_id, checksum FROM {PLUGIN_MIGRATIONS_TABLE} ORDER BY ordinal"
            ),
            parameters: Vec::new(),
            kind: DbPlanStatementKind::Select,
            max_rows: MAX_LIST_PAGE,
            result_selection: DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        }],
    }
}

/// Reads the host-private plugin migration journal.
///
/// # Errors
///
/// Returns when the journal cannot be read or ordinals are not contiguous.
pub async fn load_plugin_migration_history(
    db: &DatabaseConnection,
) -> Result<PluginMigrationHistory> {
    load_plugin_migration_history_on(db).await
}

/// Reads the journal on an already-open connection (including a backup capture
/// transaction).
///
/// # Errors
///
/// Returns when the journal cannot be read or ordinals are not contiguous.
pub async fn load_plugin_migration_history_on<C>(conn: &C) -> Result<PluginMigrationHistory>
where
    C: ConnectionTrait + StreamTrait,
{
    // A canonical read rather than the host-side typed executor: on an
    // adapter-backed connection (a read view or binding proxy) the typed
    // executor's catalog snapshot cannot be loaded host-side.
    let rows = conn
        .query_all_raw(bookclerk_db_exec::canonical_statement(
            format!(
                "SELECT ordinal, migration_id, checksum FROM {PLUGIN_MIGRATIONS_TABLE} \
                 ORDER BY ordinal"
            ),
            [],
        ))
        .await
        .map_err(|err| {
            LibraryError::Schema(format!("cannot read bookclerk_plugin_migrations: {err}"))
        })?;
    let mut parsed = Vec::with_capacity(rows.len());
    for row in &rows {
        let read = |col: &str| {
            LibraryError::Schema(format!("bookclerk_plugin_migrations.{col} is unreadable"))
        };
        parsed.push((
            row.try_get::<i64>("", "ordinal")
                .map_err(|_| read("ordinal"))?,
            row.try_get::<String>("", "migration_id")
                .map_err(|_| read("migration_id"))?,
            row.try_get::<String>("", "checksum")
                .map_err(|_| read("checksum"))?,
        ));
    }
    history_from_rows(parsed)
}

/// Builds a history from `(ordinal, migration_id, checksum)` rows in
/// ordinal order, checking that ordinals run `0..n` without gaps.
///
/// # Errors
///
/// Returns when an ordinal is out of sequence.
fn history_from_rows(
    rows: impl IntoIterator<Item = (i64, String, String)>,
) -> Result<PluginMigrationHistory> {
    let mut entries = Vec::new();
    for (i, (ordinal, migration_id, checksum)) in rows.into_iter().enumerate() {
        let expect = i64::try_from(i).unwrap_or(i64::MAX);
        if ordinal != expect {
            return Err(LibraryError::Schema(format!(
                "bookclerk_plugin_migrations ordinal {ordinal} is not contiguous (expected {expect})"
            )));
        }
        entries.push(PluginJournalEntry {
            ordinal,
            migration_id,
            checksum,
        });
    }
    Ok(PluginMigrationHistory { entries })
}

/// Parses journal rows from a typed select reply.
///
/// # Errors
///
/// Returns when row shape or ordinals are invalid.
pub fn history_from_execute_reply(reply: &ExecuteReply) -> Result<PluginMigrationHistory> {
    let Some(stmt) = reply.statements.first() else {
        return Ok(PluginMigrationHistory::default());
    };
    let mut entries = Vec::with_capacity(stmt.rows.len());
    for row in &stmt.rows {
        if row.values.len() < 3 {
            return Err(LibraryError::Schema(
                "bookclerk_plugin_migrations row is missing ordinal, migration_id, or checksum"
                    .into(),
            ));
        }
        let ordinal = match &row.values[0] {
            DbValue::Int64(n) => *n,
            other => {
                return Err(LibraryError::Schema(format!(
                    "bookclerk_plugin_migrations.ordinal must be INTEGER, got {other:?}"
                )))
            }
        };
        let migration_id = match &row.values[1] {
            DbValue::Text(s) => s.clone(),
            other => {
                return Err(LibraryError::Schema(format!(
                    "bookclerk_plugin_migrations.migration_id must be TEXT, got {other:?}"
                )))
            }
        };
        let checksum = match &row.values[2] {
            DbValue::Text(s) => s.clone(),
            other => {
                return Err(LibraryError::Schema(format!(
                    "bookclerk_plugin_migrations.checksum must be TEXT, got {other:?}"
                )))
            }
        };
        entries.push((ordinal, migration_id, checksum));
    }
    history_from_rows(entries)
}

/// Host-authored journal insert for one applied migration.
#[must_use]
pub fn plugin_journal_insert_sql(ordinal: i64, id: &str, checksum: &str) -> String {
    let at = chrono::Utc::now().to_rfc3339().replace('\'', "''");
    format!(
        "INSERT INTO {PLUGIN_MIGRATIONS_TABLE} (ordinal, migration_id, checksum, applied_at) \
         VALUES ({ordinal}, {}, {}, '{at}')",
        sql_string_literal(id),
        sql_string_literal(checksum)
    )
}

/// Portable insert-or-ignore + bump for [`PLUGIN_MIGRATION_SLOT_KEY`].
///
/// These statements run inside the same atomic apply unit as the migration
/// operations and journal append. They do not hold a lock across later
/// independent transactions.
#[must_use]
pub fn plugin_slot_lock_sql() -> Vec<String> {
    let key = sql_string_literal(PLUGIN_MIGRATION_SLOT_KEY);
    vec![
        format!("INSERT OR IGNORE INTO bookclerk_slots (slot_key, bump) VALUES ({key}, 0)"),
        format!("UPDATE bookclerk_slots SET bump = bump + 1 WHERE slot_key = {key}"),
    ]
}

/// One atomic apply unit: serialization slot, registered ops, host journal append.
#[must_use]
pub fn plugin_apply_statements(ordinal: i64, migration: &ProvenPluginMigration) -> Vec<String> {
    let mut stmts = plugin_slot_lock_sql();
    stmts.extend(migration.operations.iter().map(|op| op.sql().to_string()));
    stmts.push(plugin_journal_insert_sql(
        ordinal,
        &migration.id,
        &migration.checksum,
    ));
    stmts
}

/// Remaining atomic apply batches for RPC hosts that cannot run SeaORM apply.
///
/// # Errors
///
/// Returns [`require_history_prefix`] errors.
pub fn remaining_plugin_suffix_batches(
    history: &PluginMigrationHistory,
    registered: &PluginMigrationSequence,
) -> Result<Vec<Vec<String>>> {
    let suffix = pending_plugin_suffix(history, registered)?;
    let start = history.len();
    Ok(suffix
        .iter()
        .enumerate()
        .map(|(i, migration)| {
            let ordinal = i64::try_from(start + i).unwrap_or(i64::MAX);
            plugin_apply_statements(ordinal, migration)
        })
        .collect())
}

/// Applies the pending registered suffix. Idempotent when history already matches.
///
/// Outer loop walks durable history (exact-prefix). Each pending migration is
/// one short atomic unit: serialization-slot mutation + plugin operations +
/// journal append, with a bounded inner retry loop that does **not** consume
/// later migration capacity. There is no lock held across those independent
/// transactions. Concurrent hosts re-read durable history before applying;
/// uniqueness / conflict / an ambiguous reply causes another journal read.
/// Matching `(id, checksum)` at the expected ordinal is success.
/// Contradictory history fails closed.
///
/// # Errors
///
/// Returns when prefix verification fails, a pending migration's apply batch
/// (its operations plus the two slot statements and the journal insert)
/// exceeds `max_statements` (`0` sets no cap), apply exhausts retries, or
/// the journal is contradictory.
pub async fn apply_plugin_migrations(
    db: &DatabaseConnection,
    registered: &PluginMigrationSequence,
    max_statements: u32,
) -> Result<PluginMigrationHistory> {
    loop {
        let history = load_plugin_migration_history(db).await?;
        let Some((ordinal, migration)) = next_pending_plugin_migration(&history, registered)?
        else {
            return Ok(history);
        };
        bookclerk_plugin_abi::require_plugin_migration_apply_fits(
            &migration.id,
            migration.operations.len(),
            max_statements,
        )
        .map_err(|err| LibraryError::Schema(err.message))?;
        let catalog = plugin_binding_type_env(registered, ordinal);
        let ordinal_i64 = i64::try_from(ordinal).unwrap_or(i64::MAX);
        apply_one_plugin_migration(db, ordinal_i64, migration, registered, &catalog).await?;
    }
}

/// Applies one pending journal row (ops + marker) with lost-completion retry.
///
/// # Errors
///
/// Returns when the journal is contradictory, apply is not retryable, or
/// retries are exhausted.
async fn apply_one_plugin_migration(
    db: &DatabaseConnection,
    ordinal: i64,
    migration: &ProvenPluginMigration,
    registered: &PluginMigrationSequence,
    catalog: &SqlTypeEnv,
) -> Result<()> {
    let mut delay_ms = 20u64;
    for attempt in 0..MAX_PLUGIN_MIGRATION_APPLY_ATTEMPTS {
        let history = load_plugin_migration_history(db).await?;
        if plugin_journal_has_entry(&history, ordinal, &migration.id, &migration.checksum) {
            return Ok(());
        }
        require_history_prefix(&history, registered)?;
        let expected_len = usize::try_from(ordinal).unwrap_or(usize::MAX);
        if history.len() != expected_len {
            return Ok(());
        }
        let stmts = plugin_apply_statements(ordinal, migration);
        let operation_id = format!("plugin-migrate-ord{ordinal}-try{attempt}");
        match run_plugin_atomic(db, &operation_id, stmts, catalog).await {
            Ok(()) => return Ok(()),
            Err(err) => {
                let history = load_plugin_migration_history(db).await;
                match history {
                    Ok(observed)
                        if plugin_journal_has_entry(
                            &observed,
                            ordinal,
                            &migration.id,
                            &migration.checksum,
                        ) =>
                    {
                        return Ok(());
                    }
                    Ok(observed) => {
                        require_history_prefix(&observed, registered)?;
                        if observed.len() != expected_len {
                            return Ok(());
                        }
                        if err.is_schema_apply_retryable()
                            && attempt + 1 < MAX_PLUGIN_MIGRATION_APPLY_ATTEMPTS
                        {
                            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                            delay_ms = delay_ms.saturating_mul(2).min(250);
                            continue;
                        }
                        if err.is_schema_apply_retryable() {
                            return Err(LibraryError::Schema(format!(
                                "plugin migration `{}` exhausted retries at ordinal {ordinal}",
                                migration.id
                            )));
                        }
                        return Err(err);
                    }
                    Err(_)
                        if err.is_schema_apply_retryable()
                            && attempt + 1 < MAX_PLUGIN_MIGRATION_APPLY_ATTEMPTS =>
                    {
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                        delay_ms = delay_ms.saturating_mul(2).min(250);
                        continue;
                    }
                    Err(_) => return Err(err),
                }
            }
        }
    }
    Err(LibraryError::Schema(format!(
        "plugin migration `{}` exhausted retries at ordinal {ordinal}",
        migration.id
    )))
}

/// True when `history` already contains this `(ordinal, id, checksum)` row.
#[must_use]
pub fn plugin_journal_has_entry(
    history: &PluginMigrationHistory,
    ordinal: i64,
    id: &str,
    checksum: &str,
) -> bool {
    history
        .entries
        .iter()
        .any(|e| e.ordinal == ordinal && e.migration_id == id && e.checksum == checksum)
}

/// Runs `stmts` as one typed binding execute (ops + journal row).
///
/// # Errors
///
/// Returns when typed apply fails (uniqueness/unavailable are retryable at
/// the caller).
pub async fn run_plugin_atomic(
    db: &DatabaseConnection,
    operation_id: &str,
    stmts: Vec<String>,
    catalog: &SqlTypeEnv,
) -> Result<()> {
    let req = ExecuteRequest {
        operation_id: operation_id.into(),
        request_hash: String::new(),
        deadline_unix_ms: 0,
        statements: stmts
            .into_iter()
            .map(|sql| TypedDbStatement {
                sql,
                parameters: Vec::new(),
                kind: DbPlanStatementKind::Execute,
                max_rows: 0,
                result_selection: DbResultSelection::AffectedRows,
                parameter_sets: Vec::new(),
            })
            .collect(),
    };
    execute_typed_on_binding(db, &req, PLUGIN_TXN_TIMING, 0, catalog).await?;
    Ok(())
}
