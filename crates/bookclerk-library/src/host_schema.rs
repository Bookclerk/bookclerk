//! Host-owned schema application after a database guest connects.
//!
//! The host reads [`crate::SchemaState`] (`Uninitialized` / `Unreleased` /
//! `Frozen`) and applies remaining canonical schema as atomic units (each
//! frozen plan step, then the unreleased pack). A frozen database newer than
//! this binary fails closed. Versions live in `bookclerk_schema_migrations` rows.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bookclerk_plugin_abi::{
    DbPlanStatementKind, DbResultSelection, ExecuteRequest, TypedDbStatement,
};
use sea_orm::{ConnectionTrait, DatabaseConnection, QueryResult};
#[cfg(any(test, feature = "test-support"))]
use sea_orm::{DbBackend, Statement};

use crate::backup::{backup_library, BackupReason, BackupRequest, SchemaBackupOpts};
use crate::error::{LibraryError, Result};
use crate::migrations::{
    frozen_marker_delete_sql, frozen_marker_sql, host_migration_plan, sql_string_literal,
    unreleased_checksum, unreleased_ops, unreleased_state_marker_sql, HostMigrationStep,
    BOOKCLERK_SCHEMA_NAMESPACE, LIBRARY_LEASES_DDL, SCHEMA_MIGRATIONS_DDL, SCHEMA_VERSION,
};
use crate::schema_state::{SchemaState, SCHEMA_STATE_FROZEN, SCHEMA_STATE_UNRELEASED};
use crate::schema_walk::SchemaWalk;
use crate::sql_plan::execute_typed_on;
use crate::store_support::leases::{
    acquire_lease_on, load_lease_on, release_lease_on, renew_lease_on, LibraryLease,
    MIGRATION_LEASE,
};

/// Canonical schema apply batch: already-separate host statements plus marker.
///
/// Adapters lower each statement at execution; they must not re-split SQL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaBatch {
    /// Ordered SQL strings; the last statement is the version/state marker.
    pub statements: Vec<String>,
}

impl SchemaBatch {
    /// Builds a batch from an ordered statement list plus a trailing marker.
    #[must_use]
    pub fn from_statements_and_marker(
        stmts: impl IntoIterator<Item = impl Into<String>>,
        marker: impl Into<String>,
    ) -> Self {
        let mut statements: Vec<String> = stmts.into_iter().map(Into::into).collect();
        statements.push(marker.into());
        Self { statements }
    }

    /// Unreleased development pack plus `bookclerk_schema_migrations` unreleased row.
    #[must_use]
    pub fn unreleased(stmts: impl IntoIterator<Item = impl Into<String>>, checksum: &str) -> Self {
        Self::from_statements_and_marker(
            stmts,
            unreleased_state_marker_sql(checksum, SCHEMA_VERSION),
        )
    }
}

/// Options for [`apply_host_schema_with_options`].
#[derive(Debug, Clone, Default)]
pub struct SchemaApplyOptions {
    /// When set, write a recovery point before applying DDL to a non-empty database.
    pub backup: Option<SchemaBackupOpts>,
}

/// Requires the `schemaMigrations` versioning contract from typed
/// [`bookclerk_plugin_abi::DbCapabilities`].
///
/// The host always records versions in canonical `bookclerk_schema_migrations`
/// rows; canonical Bookclerk SQL is [`crate::migrations::current_canonical_schema`]
/// and adapters lower it for the live connection backend at execution. Plugin
/// identity and diagnostic engine names are not consulted.
///
/// # Errors
///
/// Returns [`LibraryError::Other`] when `schemaMigrations` is missing.
pub fn require_schema_migrations(caps: &bookclerk_plugin_abi::DbCapabilities) -> Result<()> {
    if caps.schema_migrations {
        Ok(())
    } else {
        Err(LibraryError::Other(anyhow::anyhow!(
            "database guest schema flags are not a known versioning contract \
             (schemaMigrations={})",
            caps.schema_migrations
        )))
    }
}

/// Applies pending host-authored DDL from the canonical migration plan.
///
/// In-process adapters (sqlite tests, native postgres tests) infer the engine
/// from the opened connection. Production plugin-host uses
/// [`apply_host_schema_with_batch_opts`] so adapters lower canonical DDL after
/// RPC.
///
/// # Errors
///
/// Returns [`LibraryError`] when a version read or DDL statement fails, the
/// database is newer than this binary, or a frozen checksum does not match.
pub async fn apply_host_schema(db: &DatabaseConnection) -> Result<()> {
    apply_host_schema_with_options(db, SchemaApplyOptions::default()).await
}

/// Applies pending host schema with optional in-place backups.
///
/// # Errors
///
/// Returns [`LibraryError`] when a version read, backup, or DDL statement fails.
pub async fn apply_host_schema_with_options(
    db: &DatabaseConnection,
    opts: SchemaApplyOptions,
) -> Result<()> {
    let exec = db.clone();
    apply_host_schema_with_batch_opts(db, opts, move |stmts| {
        let exec = exec.clone();
        async move { run_atomic_ddl(&exec, "schema-apply", stmts).await }
    })
    .await
}

/// Applies schema using `run_batch` (typed `executeAtomic`) for each version.
///
/// # Errors
///
/// Returns [`LibraryError`] when a version read, DDL statement, or batch fails.
pub async fn apply_host_schema_with_batch<F, Fut>(
    db: &DatabaseConnection,
    run_batch: F,
) -> Result<()>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    apply_host_schema_with_batch_opts(db, SchemaApplyOptions::default(), run_batch).await
}

/// Applies schema with backups using `run_batch` for each version.
///
/// # Errors
///
/// Returns [`LibraryError`] when a version read, backup, DDL, or batch fails.
pub async fn apply_host_schema_with_batch_opts<F, Fut>(
    db: &DatabaseConnection,
    opts: SchemaApplyOptions,
    mut run_batch: F,
) -> Result<()>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    reconcile_schema_state(db, &opts, &mut run_batch).await
}

/// Migrates toward `target`, including reversible downs for CLI rollback.
///
/// # Errors
///
/// Returns [`LibraryError`] when the walk cannot start, a backup fails, or DDL fails.
/// A blocked downgrade still applies every reversible step and returns the walk
/// (the caller treats `blocked` / `stopped_at != target` as failure).
pub async fn migrate_host_schema_to(
    db: &DatabaseConnection,
    target: i64,
    opts: SchemaApplyOptions,
) -> Result<SchemaWalk> {
    let exec = db.clone();
    migrate_host_schema_to_with_batch(db, target, opts, move |stmts| {
        let exec = exec.clone();
        async move { run_atomic_ddl(&exec, "schema-migrate", stmts).await }
    })
    .await
}

/// Migrates toward `target` using `run_batch` (typed `executeAtomic`) per version.
///
/// A walk that writes anything (backup or DDL) runs under the
/// [`MIGRATION_LEASE`] library lease, like a start that migrates: it waits
/// up to [`MIGRATION_LEASE_WAIT`] for another migrator, renews the lease
/// while it works, and checks it before every DDL batch. A no-op walk only
/// checks the database and takes no lease.
///
/// # Errors
///
/// Returns [`LibraryError`] when the walk cannot start, a backup fails, a
/// batch fails, another migrator holds the lease past the wait, or the lease
/// is lost mid-walk.
pub async fn migrate_host_schema_to_with_batch<F, Fut>(
    db: &DatabaseConnection,
    target: i64,
    opts: SchemaApplyOptions,
    mut run_batch: F,
) -> Result<SchemaWalk>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    ensure_schema_migrations(db).await?;
    let state = current_schema_state(db).await?;
    let plan = host_migration_plan();
    if let SchemaState::Frozen { version, .. } = &state {
        verify_applied_checksums(db, &plan, *version).await?;
    }
    // Nothing to write (or a walk that cannot start): answer from this one
    // read, without creating `library_leases` or taking the lease. Re-planning
    // here could see another migrator's change and write outside the lease.
    let planned = crate::schema_walk::plan_schema_walk_from_state(&plan, &state, target)?;
    if planned.is_noop() {
        return Ok(planned);
    }
    run_under_migration_lease(
        db,
        &mut run_batch,
        LeasedMigration::WalkTo {
            target,
            opts: &opts,
        },
    )
    .await?
    .ok_or_else(|| {
        LibraryError::Schema("schema walk under the migration lease returned no walk".into())
    })
}

/// How long a schema migration lease lasts without renewal. The migrator
/// renews it every third of this while it works.
pub const MIGRATION_LEASE_TTL: Duration = Duration::from_secs(120);

/// How long a starter waits for another starter's migration before it fails
/// closed. Longer than [`MIGRATION_LEASE_TTL`], so a migrator that died is
/// replaced by a waiter rather than failing every waiter.
pub const MIGRATION_LEASE_WAIT: Duration = Duration::from_secs(300);

/// True when `state` needs DDL from this binary (as opposed to a check that
/// passes or fails without writing).
fn schema_needs_migration(state: &SchemaState) -> bool {
    match state {
        SchemaState::Uninitialized => true,
        SchemaState::Unreleased { .. } => false,
        SchemaState::Frozen { version, .. } => {
            let max_plan = host_migration_plan()
                .iter()
                .map(|s| s.version)
                .max()
                .unwrap_or(0);
            // A newer frozen database is refused by the check, not migrated.
            *version <= max_plan && (*version < max_plan || !unreleased_ops().is_empty())
        }
    }
}

/// True when `state` is exactly the schema this binary applies: a start
/// against it neither migrates nor fails closed.
#[must_use]
pub fn schema_state_compatible(state: &SchemaState) -> bool {
    match state {
        SchemaState::Uninitialized => false,
        SchemaState::Unreleased {
            base_version,
            checksum,
        } => *base_version == SCHEMA_VERSION && *checksum == unreleased_checksum(),
        SchemaState::Frozen { version, .. } => {
            unreleased_ops().is_empty()
                && host_migration_plan().iter().map(|s| s.version).max() == Some(*version)
        }
    }
}

/// A holder id unique to this migration attempt: the process plus a nonce.
fn migration_holder() -> String {
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    format!("pid{}-{}", std::process::id(), &nonce[..12])
}

/// Reconciles durable [`SchemaState`] with this binary's current canonical schema.
///
/// A database that already matches is only checked. One that needs DDL is
/// migrated under the [`MIGRATION_LEASE`] library lease, so concurrent
/// starters against one database produce exactly one migrator: the others
/// poll until the schema matches (then check it like any start), take the
/// lease over if the migrator's lease expires, and fail closed after
/// [`MIGRATION_LEASE_WAIT`]. Every DDL batch is fenced on the lease.
async fn reconcile_schema_state<F, Fut>(
    db: &DatabaseConnection,
    opts: &SchemaApplyOptions,
    run_batch: &mut F,
) -> Result<()>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    ensure_schema_migrations(db).await?;
    let state = current_schema_state(db).await?;
    if !schema_needs_migration(&state) {
        return reconcile_state_once(db, opts, run_batch, state).await;
    }
    run_under_migration_lease(db, run_batch, LeasedMigration::Reconcile(opts))
        .await
        .map(|_| ())
}

/// What a holder of the [`MIGRATION_LEASE`] runs.
#[derive(Debug, Clone, Copy)]
#[doc(hidden)]
pub enum LeasedMigration<'a> {
    /// Reconcile with this binary's schema (a start).
    Reconcile(&'a SchemaApplyOptions),
    /// Walk toward `target` (`bookclerk db migrate`).
    WalkTo {
        /// Frozen revision to walk to.
        target: i64,
        /// Backup options for the walk.
        opts: &'a SchemaApplyOptions,
    },
}

/// Creates `library_leases`, takes the [`MIGRATION_LEASE`] (waiting up to
/// [`MIGRATION_LEASE_WAIT`] for another migrator), runs `what` under it, and
/// releases it. Returns the walk for [`LeasedMigration::WalkTo`].
///
/// A start that waits stops waiting once the schema matches and checks it
/// like any start; a walk keeps waiting for the lease.
async fn run_under_migration_lease<F, Fut>(
    db: &DatabaseConnection,
    run_batch: &mut F,
    what: LeasedMigration<'_>,
) -> Result<Option<SchemaWalk>>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    // The lease table is part of the pack being applied; create it first.
    // Concurrent `CREATE TABLE IF NOT EXISTS` can still collide on
    // PostgreSQL's catalog; the loser retries and finds the table. An
    // ambiguous failure (a lost commit reply) is settled by reading the
    // table: if it is there, the statement committed.
    let mut attempt = 0;
    loop {
        match run_batch(vec![LIBRARY_LEASES_DDL.to_string()]).await {
            Ok(()) => break,
            Err(_) if load_lease_on(db, MIGRATION_LEASE).await.is_ok() => break,
            Err(err) if err.is_schema_apply_retryable() => {
                attempt += 1;
                if attempt >= 8 {
                    return Err(err);
                }
                tokio::time::sleep(Duration::from_millis(20 * attempt)).await;
            }
            Err(err) => return Err(err),
        }
    }
    let holder = migration_holder();
    let deadline = tokio::time::Instant::now() + migration_lease_wait();
    let mut delay = Duration::from_millis(50);
    loop {
        if let Some(lease) =
            acquire_lease_on(db, MIGRATION_LEASE, &holder, migration_lease_ttl()).await?
        {
            let result = migrate_under_lease(db, run_batch, &lease, what).await;
            if let Err(err) = release_lease_on(db, &lease).await {
                tracing::warn!(error = %err, "schema migration lease release failed");
            }
            return result;
        }
        if let LeasedMigration::Reconcile(opts) = what {
            let state = current_schema_state(db).await?;
            if !schema_needs_migration(&state) {
                return reconcile_state_once(db, opts, run_batch, state)
                    .await
                    .map(|()| None);
            }
        }
        if tokio::time::Instant::now() >= deadline {
            let current = load_lease_on(db, MIGRATION_LEASE).await?;
            return Err(LibraryError::Schema(format!(
                "another starter is migrating this database ({}); gave up after {}s. \
                 Retry once it finishes",
                current.map_or_else(
                    || "lease holder unknown".to_string(),
                    |lease| format!("lease holder {} token {}", lease.holder, lease.token)
                ),
                migration_lease_wait().as_secs()
            )));
        }
        tokio::time::sleep(delay).await;
        delay = (delay * 2).min(Duration::from_secs(1));
    }
}

/// Runs `what` while holding `lease`: re-reads the state (a previous holder
/// may have finished), fences each DDL batch on the lease, and renews the
/// lease in the background so a long pre-migrate backup or DDL batch does
/// not lose it. Once the renewer has given the lease up as lost, the next
/// DDL batch is refused.
#[doc(hidden)]
pub async fn migrate_under_lease<F, Fut>(
    db: &DatabaseConnection,
    run_batch: &mut F,
    lease: &LibraryLease,
    what: LeasedMigration<'_>,
) -> Result<Option<SchemaWalk>>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let ttl = migration_lease_ttl();
    let lost = AtomicBool::new(false);
    let work = async {
        let lost = &lost;
        let mut fenced = |stmts: Vec<String>| {
            let fence = renew_lease_on(db, lease, ttl);
            let batch = run_batch(stmts);
            async move {
                if lost.load(Ordering::SeqCst) || fence.await?.is_none() {
                    return Err(LibraryError::Schema(format!(
                        "lost the schema migration lease (token {}) before a DDL batch; \
                         another starter may have taken over",
                        lease.token
                    )));
                }
                batch.await
            }
        };
        match what {
            LeasedMigration::Reconcile(opts) => {
                let state = current_schema_state(db).await?;
                reconcile_state_once(db, opts, &mut fenced, state).await?;
                Ok(None)
            }
            LeasedMigration::WalkTo { target, opts } => {
                let walk = prepare_schema_change(db, target, opts).await?;
                apply_walk_batch(db, &walk, &mut fenced).await?;
                Ok(Some(walk))
            }
        }
    };
    let renew = async {
        keep_migration_lease(|| renew_lease_on(db, lease, ttl), ttl, &lost).await;
        // The lease is gone: stop renewing; the fence refuses the next batch.
        std::future::pending::<()>().await;
    };
    tokio::select! {
        result = work => result,
        () = renew => unreachable!("renewal never completes"),
    }
}

/// Renews a migration lease every third of `ttl` until it is lost, then sets
/// `lost` and returns.
///
/// A renewal error is retried on the next tick: the lease is still ours
/// until it expires. The lease counts as lost once a renewal finds it taken
/// or expired, or once renewals have failed for a full `ttl` since the last
/// one that succeeded (so it may have expired and been taken over).
#[doc(hidden)]
pub async fn keep_migration_lease<R, RFut>(mut renew: R, ttl: Duration, lost: &AtomicBool)
where
    R: FnMut() -> RFut,
    RFut: Future<Output = Result<Option<LibraryLease>>>,
{
    let mut renewed_at = tokio::time::Instant::now();
    loop {
        tokio::time::sleep(ttl / 3).await;
        let attempt = tokio::time::Instant::now();
        match renew().await {
            Ok(Some(_)) => renewed_at = attempt,
            Ok(None) => {
                tracing::warn!("schema migration lease lost; refusing further DDL");
                break;
            }
            Err(err) if renewed_at.elapsed() >= ttl => {
                tracing::warn!(
                    error = %err,
                    "schema migration lease not renewed for a full TTL; refusing further DDL"
                );
                break;
            }
            Err(err) => {
                tracing::warn!(error = %err, "schema migration lease renewal failed; retrying");
            }
        }
    }
    lost.store(true, Ordering::SeqCst);
}

/// The migration lease TTL ([`MIGRATION_LEASE_TTL`]).
#[cfg(not(any(test, feature = "test-support")))]
fn migration_lease_ttl() -> Duration {
    MIGRATION_LEASE_TTL
}

/// The bounded wait for another migrator ([`MIGRATION_LEASE_WAIT`]).
#[cfg(not(any(test, feature = "test-support")))]
fn migration_lease_wait() -> Duration {
    MIGRATION_LEASE_WAIT
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    /// Test override of `(ttl, wait)` for the migration lease.
    #[doc(hidden)]
    pub static MIGRATION_LEASE_TIMING: std::cell::Cell<Option<(Duration, Duration)>> =
        const { std::cell::Cell::new(None) };
}

/// The migration lease TTL ([`MIGRATION_LEASE_TTL`]).
#[cfg(any(test, feature = "test-support"))]
fn migration_lease_ttl() -> Duration {
    MIGRATION_LEASE_TIMING
        .with(std::cell::Cell::get)
        .map_or(MIGRATION_LEASE_TTL, |(ttl, _)| ttl)
}

/// The bounded wait for another migrator ([`MIGRATION_LEASE_WAIT`]).
#[cfg(any(test, feature = "test-support"))]
fn migration_lease_wait() -> Duration {
    MIGRATION_LEASE_TIMING
        .with(std::cell::Cell::get)
        .map_or(MIGRATION_LEASE_WAIT, |(_, wait)| wait)
}

/// Checks `state` against this binary and applies what it is missing.
async fn reconcile_state_once<F, Fut>(
    db: &DatabaseConnection,
    opts: &SchemaApplyOptions,
    run_batch: &mut F,
    state: SchemaState,
) -> Result<()>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    match state {
        SchemaState::Uninitialized => apply_unreleased_pack(db, run_batch).await,
        SchemaState::Unreleased {
            base_version,
            checksum,
        } => {
            let expected = unreleased_checksum();
            if base_version != SCHEMA_VERSION {
                return Err(LibraryError::Schema(format!(
                    "unreleased@base{base_version}+{checksum} is not based on this binary's \
                     frozen line (base {SCHEMA_VERSION}); recreate the database \
                     (`cargo reset --yes`)"
                )));
            }
            if checksum == expected {
                if base_version > 0 {
                    verify_applied_checksums(db, &host_migration_plan(), base_version).await?;
                }
                Ok(())
            } else {
                Err(LibraryError::Schema(format!(
                    "unreleased schema checksum {checksum} does not match this binary ({expected}); \
                     recreate the database (`cargo reset --yes`) — Bookclerk will not reshape \
                     an unreleased development schema in place"
                )))
            }
        }
        SchemaState::Frozen { version, checksum } => {
            let plan = host_migration_plan();
            let max_plan = plan.iter().map(|s| s.version).max().unwrap_or(0);
            if version > max_plan {
                return Err(LibraryError::Schema(format!(
                    "database is frozen@{version}+{checksum}, newer than this binary \
                     (frozen plan ends at {max_plan}); run a newer Bookclerk binary, \
                     or restore a backup captured with a binary that knows that freeze"
                )));
            }
            let walk = prepare_schema_change(db, SCHEMA_VERSION, opts).await?;
            apply_walk_batch(db, &walk, run_batch).await?;
            if !unreleased_ops().is_empty() {
                apply_unreleased_bucket(db, run_batch).await?;
            }
            Ok(())
        }
    }
}

/// Reads explicit [`SchemaState`] in the Bookclerk host/bootstrap namespace.
///
/// An empty `bookclerk_schema_migrations` table is uninitialized; leftover SQLite
/// `PRAGMA user_version` is ignored.
///
/// # Errors
///
/// Returns [`LibraryError::Schema`] on malformed, partial, or contradictory markers.
pub async fn current_schema_state(db: &DatabaseConnection) -> Result<SchemaState> {
    current_schema_state_in(db, BOOKCLERK_SCHEMA_NAMESPACE).await
}

/// Reads explicit [`SchemaState`] for one ledger `namespace`.
///
/// Host library and binding bootstrap use [`BOOKCLERK_SCHEMA_NAMESPACE`].
/// Frozen checksums are verified against [`host_migration_plan`] only for
/// the Bookclerk namespace. Plugin-owned history uses `bookclerk_plugin_migrations`,
/// not this ledger.
///
/// # Errors
///
/// Returns [`LibraryError::Schema`] on malformed, partial, or contradictory markers.
pub async fn current_schema_state_in(
    db: &DatabaseConnection,
    namespace: &str,
) -> Result<SchemaState> {
    let host_ns = namespace == BOOKCLERK_SCHEMA_NAMESPACE;
    let rows = match query_schema_migration_rows(db, namespace).await {
        Ok(rows) => rows,
        Err(_) => {
            if host_ns && host_tables_present(db).await? {
                // A peer may hold a schema lock, or have just committed. Re-read
                // before treating "tables without a readable marker" as durable.
                if let Ok(rows) = query_schema_migration_rows(db, namespace).await {
                    if let Some(state) = schema_state_from_migration_rows(rows, host_ns)? {
                        return Ok(state);
                    }
                }
                return Err(LibraryError::Schema(
                    "database has host tables but no readable bookclerk_schema_migrations state; \
                     recreate the database (`cargo reset --yes`)"
                        .into(),
                ));
            }
            return Ok(SchemaState::Uninitialized);
        }
    };

    if let Some(state) = schema_state_from_migration_rows(rows, host_ns)? {
        return Ok(state);
    }
    if host_ns && host_tables_present(db).await? {
        // Concurrent apply: the empty SELECT can lose to a peer COMMIT that
        // writes host tables and the marker together. Re-read the marker
        // before fail-closed.
        if let Ok(rows) = query_schema_migration_rows(db, namespace).await {
            if let Some(state) = schema_state_from_migration_rows(rows, host_ns)? {
                return Ok(state);
            }
        }
        return Err(LibraryError::Schema(
            "host tables exist without a schema state marker; recreate (`cargo reset --yes`)"
                .into(),
        ));
    }
    Ok(SchemaState::Uninitialized)
}

/// Reads [`SchemaState`] from `bookclerk_schema_migrations` on an already-open connection
/// (including a backup capture transaction).
///
/// # Errors
///
/// Returns when the marker table is missing, unreadable, or has no state row.
pub(crate) async fn schema_state_from_conn<C>(conn: &C) -> Result<SchemaState>
where
    C: ConnectionTrait,
{
    schema_state_from_conn_in(conn, BOOKCLERK_SCHEMA_NAMESPACE).await
}

/// Reads [`SchemaState`] for `namespace` on an already-open connection.
///
/// # Errors
///
/// Returns when the marker table is missing, unreadable, or has no state row.
pub(crate) async fn schema_state_from_conn_in<C>(conn: &C, namespace: &str) -> Result<SchemaState>
where
    C: ConnectionTrait,
{
    let rows = conn
        .query_all_raw(bookclerk_db_exec::canonical_statement(
            schema_migrations_select_sql(namespace),
            std::iter::empty::<sea_orm::Value>(),
        ))
        .await
        .map_err(|err| {
            LibraryError::Schema(format!(
                "backup cannot re-read bookclerk_schema_migrations inside the capture transaction: {err}"
            ))
        })?;
    match schema_state_from_migration_rows(rows, namespace == BOOKCLERK_SCHEMA_NAMESPACE)? {
        Some(state) => Ok(state),
        None if namespace == BOOKCLERK_SCHEMA_NAMESPACE => Err(LibraryError::Schema(
            "backup capture found bookclerk_schema_migrations without a state marker \
             for namespace `bookclerk`"
                .into(),
        )),
        None => Ok(SchemaState::Uninitialized),
    }
}

/// Loads namespaced `bookclerk_schema_migrations` version/state/checksum rows.
async fn query_schema_migration_rows(
    db: &DatabaseConnection,
    namespace: &str,
) -> std::result::Result<Vec<QueryResult>, sea_orm::DbErr> {
    let sql = schema_migrations_select_sql(namespace);
    bookclerk_db_exec::query_canonical(db, &sql, std::iter::empty::<sea_orm::Value>()).await
}

/// `SELECT` for one ledger namespace.
fn schema_migrations_select_sql(namespace: &str) -> String {
    format!(
        "SELECT version, state, checksum FROM bookclerk_schema_migrations WHERE namespace = {}",
        sql_string_literal(namespace)
    )
}

/// Postgres `INTEGER` is int4 (`i32`); SQLite INTEGER affinity is `i64`.
///
/// Ledger cells are read by name only: on the host's proxied connection the
/// row's columns are sorted by name, so a positional fallback would read
/// another column (see [`crate::column_read`]).
fn schema_migration_version(row: &QueryResult) -> Option<i64> {
    row.try_get::<i64>("", "version")
        .ok()
        .or_else(|| row.try_get::<i32>("", "version").ok().map(i64::from))
}

/// Interprets `bookclerk_schema_migrations` rows. `Ok(None)` means the table exists but
/// has no unreleased or frozen marker.
///
/// When `verify_host_plan` is true, frozen checksums are checked against
/// [`host_migration_plan`]. Non-bookclerk namespaces skip that host-plan
/// check (legacy rows only; plugin history is `bookclerk_plugin_migrations`).
/// engine verifies the installed plugin plan.
fn schema_state_from_migration_rows(
    rows: Vec<QueryResult>,
    verify_host_plan: bool,
) -> Result<Option<SchemaState>> {
    let mut unreleased = None;
    let mut frozen: Vec<(i64, String)> = Vec::new();
    for row in rows {
        let version = schema_migration_version(&row).ok_or_else(|| {
            LibraryError::Schema("bookclerk_schema_migrations row is missing version".into())
        })?;
        let state = row.try_get::<String>("", "state").ok().unwrap_or_default();
        let checksum = row
            .try_get::<String>("", "checksum")
            .ok()
            .unwrap_or_default();
        if checksum.is_empty() {
            return Err(LibraryError::Schema(
                "bookclerk_schema_migrations row is missing a checksum".into(),
            ));
        }
        match state.as_str() {
            SCHEMA_STATE_UNRELEASED => {
                if unreleased.is_some() {
                    return Err(LibraryError::Schema(
                        "bookclerk_schema_migrations has multiple unreleased rows".into(),
                    ));
                }
                unreleased = Some((version, checksum));
            }
            SCHEMA_STATE_FROZEN => frozen.push((version, checksum)),
            "" => {
                return Err(LibraryError::Schema(
                    "bookclerk_schema_migrations row is missing state; unsupported old metadata — \
                     recreate (`cargo reset --yes`)"
                        .into(),
                ));
            }
            other => {
                return Err(LibraryError::Schema(format!(
                    "unrecognized bookclerk_schema_migrations.state `{other}`"
                )));
            }
        }
    }

    if let Some((base_version, checksum)) = unreleased {
        if base_version < 0 {
            return Err(LibraryError::Schema(format!(
                "unreleased base version {base_version} is invalid"
            )));
        }
        let max_frozen = frozen.iter().map(|(v, _)| *v).max();
        match max_frozen {
            None if base_version != 0 => {
                return Err(LibraryError::Schema(format!(
                    "unreleased@base{base_version} has no frozen base row; \
                     recreate (`cargo reset --yes`)"
                )));
            }
            Some(frozen_version) if frozen_version != base_version => {
                return Err(LibraryError::Schema(format!(
                    "unreleased@base{base_version} does not match frozen@{frozen_version}; \
                     recreate (`cargo reset --yes`)"
                )));
            }
            _ => {}
        }
        let found: HashMap<i64, String> = frozen.into_iter().collect();
        if verify_host_plan {
            verify_frozen_checksums(&host_migration_plan(), &found, base_version)?;
        }
        return Ok(Some(SchemaState::Unreleased {
            base_version,
            checksum,
        }));
    }
    if let Some((version, checksum)) = frozen.iter().cloned().max_by_key(|(v, _)| *v) {
        if version < 1 {
            return Err(LibraryError::Schema(format!(
                "frozen schema version {version} is invalid"
            )));
        }
        let found: HashMap<i64, String> = frozen.into_iter().collect();
        if verify_host_plan {
            verify_frozen_checksums(&host_migration_plan(), &found, version)?;
        }
        return Ok(Some(SchemaState::Frozen { version, checksum }));
    }
    Ok(None)
}

/// True when a concurrent apply can look like a durable missing marker.
#[doc(hidden)]
pub fn is_schema_marker_visibility_race(err: &LibraryError) -> bool {
    match err {
        LibraryError::Schema(msg) => {
            msg.contains("without a schema state marker")
                || msg.contains("no readable bookclerk_schema_migrations state")
        }
        _ => false,
    }
}

/// True when a host table (`accounts`) exists without relying on schema state.
async fn host_tables_present(db: &DatabaseConnection) -> Result<bool> {
    crate::backup::util::table_exists(db, "accounts").await
}

/// `INSERT` for the unreleased `bookclerk_schema_migrations` row (no `PRAGMA user_version`).
///
/// `base_version` is the highest frozen revision this pack sits on (`0` before
/// any freeze). It is stored in `bookclerk_schema_migrations.version` and is not an
/// identity for uninitialized databases.
#[doc(hidden)]
pub fn unreleased_marker_sql(checksum: &str, base_version: i64) -> String {
    unreleased_state_marker_sql(checksum, base_version)
}

/// Applies frozen plan steps, then the unreleased pack, on a fresh database.
///
/// When `unreleased` is empty, the database ends [`SchemaState::Frozen`] at the
/// last plan version (or stays uninitialized if the plan is also empty). When
/// the unreleased bucket is non-empty, frozen checksums are recorded first.
async fn apply_unreleased_pack<F, Fut>(db: &DatabaseConnection, run_batch: &mut F) -> Result<()>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    apply_fresh_schema(
        db,
        run_batch,
        &host_migration_plan(),
        unreleased_ops(),
        SCHEMA_VERSION,
    )
    .await
}

/// Testable fresh-init apply: frozen steps then optional unreleased marker.
#[doc(hidden)]
pub async fn apply_fresh_schema<F, Fut>(
    db: &DatabaseConnection,
    run_batch: &mut F,
    plan: &[HostMigrationStep],
    unreleased: &[crate::migrations::MigrationOp],
    schema_version: i64,
) -> Result<()>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    ensure_schema_migrations(db).await?;
    for step in plan {
        crate::migrations::prove_migration_ops(step.steps)?;
        if let Some(down) = step.down {
            crate::migrations::prove_migration_ops(down)?;
        }
        apply_one_schema_migration_with_batch(db, step, run_batch).await?;
    }
    if unreleased.is_empty() {
        return Ok(());
    }
    crate::migrations::prove_migration_ops(unreleased)?;
    apply_unreleased_ops(
        db,
        run_batch,
        unreleased,
        &crate::migrations::migration_ops_checksum(unreleased, None),
        schema_version,
    )
    .await
}

/// Fresh-init helper for tests using the default atomic DDL runner.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub async fn apply_fresh_schema_sqlite(
    db: &DatabaseConnection,
    plan: &[HostMigrationStep],
    unreleased: &[crate::migrations::MigrationOp],
    schema_version: i64,
) -> Result<()> {
    let exec = db.clone();
    let mut run_batch = move |stmts: Vec<String>| {
        let exec = exec.clone();
        async move { run_atomic_ddl(&exec, "schema-apply", stmts).await }
    };
    apply_fresh_schema(db, &mut run_batch, plan, unreleased, schema_version).await
}

/// Applies only [`crate::migrations::unreleased_ops`] after frozen ups.
async fn apply_unreleased_bucket<F, Fut>(db: &DatabaseConnection, run_batch: &mut F) -> Result<()>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    apply_unreleased_ops(
        db,
        run_batch,
        unreleased_ops(),
        &unreleased_checksum(),
        SCHEMA_VERSION,
    )
    .await
}

/// Applies one unreleased op list plus the checksum marker.
async fn apply_unreleased_ops<F, Fut>(
    db: &DatabaseConnection,
    run_batch: &mut F,
    ops: &[crate::migrations::MigrationOp],
    checksum: &str,
    base_version: i64,
) -> Result<()>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let batch = SchemaBatch::from_statements_and_marker(
        ops.iter().map(|op| op.sql().to_string()),
        unreleased_marker_sql(checksum, base_version),
    );
    let stmts = batch.statements;
    let mut delay_ms = 20u64;
    for attempt in 0..8 {
        match run_batch(stmts.clone()).await {
            Ok(()) => return Ok(()),
            Err(err) => match current_schema_state(db).await {
                Ok(SchemaState::Unreleased {
                    checksum: applied, ..
                }) if applied == checksum => return Ok(()),
                Err(state_err) if is_schema_marker_visibility_race(&state_err) => {
                    if attempt + 1 < 8 {
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                        delay_ms = delay_ms.saturating_mul(2).min(250);
                        continue;
                    }
                    return Err(state_err);
                }
                Ok(_) | Err(_) => {
                    if attempt + 1 < 8 && err.is_schema_apply_retryable() {
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                        delay_ms = delay_ms.saturating_mul(2).min(250);
                        continue;
                    }
                    return Err(err);
                }
            },
        }
    }
    Err(LibraryError::Schema(
        "unreleased schema apply exhausted retries".into(),
    ))
}

/// Reads explicit [`SchemaState`], verifies frozen checksums, backs up, and plans a walk.
async fn prepare_schema_change(
    db: &DatabaseConnection,
    target: i64,
    opts: &SchemaApplyOptions,
) -> Result<SchemaWalk> {
    ensure_schema_migrations(db).await?;
    let state = current_schema_state(db).await?;
    let plan = host_migration_plan();
    if let SchemaState::Frozen { version, .. } = &state {
        verify_applied_checksums(db, &host_migration_plan(), *version).await?;
    }
    let walk = crate::schema_walk::plan_schema_walk_from_state(&plan, &state, target)?;
    if !walk.is_noop() {
        if let Some(snap) = opts.backup.as_ref() {
            if !matches!(state, SchemaState::Uninitialized) {
                let req = BackupRequest {
                    files_dir: snap.files_dir.clone(),
                    schema_state: state.clone(),
                    reason: BackupReason::PreMigrate,
                    to_version: walk.stopped_at,
                    include_plugin_databases: snap.include_plugin_databases,
                    consistent_backup_read: snap.consistent_backup_read,
                    backend_at_capture: snap.backend_at_capture.clone(),
                    max_result_rows: snap.max_result_rows.max(1),
                    max_result_bytes: snap.max_result_bytes.max(1),
                    max_atomic_result_bytes: snap.max_atomic_result_bytes.max(1),
                    plugin_units: snap.plugin_units.clone(),
                    adapter: snap.adapter.clone(),
                    handles: snap.handles.clone(),
                    in_process: false,
                };
                backup_library(db, &req).await?;
            }
        }
    }
    Ok(walk)
}

/// Applies a prepared walk using a guest `run_batch` closure.
async fn apply_walk_batch<F, Fut>(
    db: &DatabaseConnection,
    walk: &SchemaWalk,
    run_batch: &mut F,
) -> Result<()>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    for step in &walk.ups {
        apply_one_schema_migration_with_batch(db, step, run_batch).await?;
    }
    for step in &walk.downs {
        let stmts = down_statements(step);
        run_batch(stmts).await?;
    }
    Ok(())
}

/// Frozen revision when the database is [`SchemaState::Frozen`]; otherwise `0`.
///
/// This is **not** a discriminator for uninitialized vs unreleased. Prefer
/// [`current_schema_state`]. `0` means “no frozen revision,” never “applied
/// development schema.”
///
/// # Errors
///
/// Returns when the state query fails or the marker is malformed.
pub async fn current_schema_version(db: &DatabaseConnection) -> Result<i64> {
    Ok(current_schema_state(db)
        .await?
        .frozen_version()
        .unwrap_or(0))
}

/// Fails closed when this binary cannot interpret the target database's
/// schema history well enough to drop every unknown table before restore.
///
/// Uninitialized targets are replaceable. Frozen history newer than this
/// binary, unreleased checksums this binary does not know, and unreadable
/// markers are not.
///
/// # Errors
///
/// Returns [`LibraryError::Schema`] when the target is newer or uninterpretable.
pub async fn ensure_restore_target_is_replaceable(db: &DatabaseConnection) -> Result<()> {
    let state = current_schema_state(db).await?;
    let plan = host_migration_plan();
    match state {
        SchemaState::Uninitialized => Ok(()),
        SchemaState::Frozen { version, checksum } => {
            let max_plan = plan.iter().map(|s| s.version).max().unwrap_or(0);
            if version > max_plan {
                return Err(LibraryError::Schema(format!(
                    "restore target is frozen@{version}+{checksum}, newer than this binary \
                     (frozen plan ends at {max_plan}); run a newer Bookclerk binary"
                )));
            }
            verify_applied_checksums(db, &plan, version).await
        }
        SchemaState::Unreleased {
            base_version,
            checksum,
        } => {
            if base_version > SCHEMA_VERSION {
                return Err(LibraryError::Schema(format!(
                    "restore target is unreleased@base{base_version}+{checksum}, newer than \
                     this binary (base {SCHEMA_VERSION}); run a newer Bookclerk binary"
                )));
            }
            let expected = unreleased_checksum();
            if checksum != expected {
                return Err(LibraryError::Schema(format!(
                    "restore target unreleased checksum {checksum} is not this binary \
                     ({expected}); reset or recreate the database — this binary cannot \
                     list unknown tables to drop"
                )));
            }
            if base_version > 0 {
                verify_applied_checksums(db, &plan, base_version).await?;
            }
            Ok(())
        }
    }
}

/// Canonical DDL plus the `bookclerk_schema_migrations` insert.
fn version_marker_statements(step: &HostMigrationStep) -> Vec<String> {
    let mut stmts: Vec<String> = step.steps.iter().map(|op| op.sql().to_string()).collect();
    stmts.push(schema_migrations_insert(step));
    stmts
}

/// Reverse DDL plus deletion of this step's `bookclerk_schema_migrations` row.
fn down_statements(step: &HostMigrationStep) -> Vec<String> {
    let mut stmts = Vec::new();
    if let Some(down) = step.down {
        stmts.extend(down.iter().map(|op| op.sql().to_string()));
    }
    stmts.push(frozen_marker_delete_sql(
        BOOKCLERK_SCHEMA_NAMESPACE,
        step.version,
    ));
    stmts
}

/// `INSERT` for `bookclerk_schema_migrations` including checksum, app version, and timestamp.
fn schema_migrations_insert(step: &HostMigrationStep) -> String {
    frozen_marker_sql(BOOKCLERK_SCHEMA_NAMESPACE, step.version, &step.checksum())
}

/// Refuses when a stored checksum is missing, unreadable, or does not match
/// this binary's frozen SQL.
pub(crate) async fn verify_applied_checksums<C>(
    conn: &C,
    plan: &[HostMigrationStep],
    current: i64,
) -> Result<()>
where
    C: ConnectionTrait,
{
    if current <= 0 {
        return Ok(());
    }
    let rows = conn
        .query_all_raw(bookclerk_db_exec::canonical_statement(
            schema_migrations_select_sql(BOOKCLERK_SCHEMA_NAMESPACE),
            std::iter::empty::<sea_orm::Value>(),
        ))
        .await
        .map_err(|err| {
            LibraryError::Schema(format!(
                "schema version {current} is applied but checksum metadata is unreadable: {err}"
            ))
        })?;
    let mut found_by_version = HashMap::new();
    for row in rows {
        let state = row.try_get::<String>("", "state").ok().unwrap_or_default();
        if state != SCHEMA_STATE_FROZEN {
            continue;
        }
        let version = schema_migration_version(&row).unwrap_or(0);
        let checksum = row
            .try_get::<String>("", "checksum")
            .ok()
            .unwrap_or_default();
        found_by_version.insert(version, checksum);
    }
    verify_frozen_checksums(plan, &found_by_version, current)
}

/// Refuses when frozen `bookclerk_schema_migrations` rows through `through_version` are
/// missing or do not match this binary's plan.
#[doc(hidden)]
pub fn verify_frozen_checksums(
    plan: &[HostMigrationStep],
    found_by_version: &HashMap<i64, String>,
    through_version: i64,
) -> Result<()> {
    if through_version <= 0 {
        return Ok(());
    }
    for step in plan.iter().filter(|s| s.version <= through_version) {
        let expected = step.checksum();
        let found = found_by_version
            .get(&step.version)
            .map(String::as_str)
            .unwrap_or("");
        if found.is_empty() {
            return Err(LibraryError::Schema(format!(
                "schema version {} is applied but checksum metadata is missing; \
                 restore a backup or recreate the library",
                step.version
            )));
        }
        if found != expected {
            return Err(LibraryError::Schema(format!(
                "schema version {} checksum mismatch (database {found}, binary {expected}); \
                 the frozen migration was edited",
                step.version
            )));
        }
    }
    Ok(())
}

/// Applies one `bookclerk_schema_migrations` step via `run_batch`.
async fn apply_one_schema_migration_with_batch<F, Fut>(
    db: &DatabaseConnection,
    step: &HostMigrationStep,
    run_batch: &mut F,
) -> Result<()>
where
    F: FnMut(Vec<String>) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let version = step.version;
    let mut delay_ms = 20u64;
    let mut last_err = None;
    for attempt in 0..8 {
        if schema_versions_applied(db).await?.contains(&version) {
            return Ok(());
        }
        let stmts = version_marker_statements(step);
        match run_batch(stmts).await {
            Ok(()) => return Ok(()),
            Err(err)
                if matches!(
                    err,
                    LibraryError::Conflict(_) | LibraryError::Unavailable(_)
                ) =>
            {
                if schema_versions_applied(db).await?.contains(&version) {
                    return Ok(());
                }
                if attempt + 1 < 8 && matches!(err, LibraryError::Unavailable(_)) {
                    last_err = Some(err);
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    delay_ms = delay_ms.saturating_mul(2).min(250);
                    continue;
                }
                if matches!(err, LibraryError::Conflict(_)) {
                    tokio::time::sleep(Duration::from_millis(15)).await;
                    last_err = Some(err);
                    continue;
                }
                return Err(err);
            }
            Err(err) => return Err(err),
        }
    }
    if schema_versions_applied(db).await?.contains(&version) {
        return Ok(());
    }
    Err(last_err.expect("bookclerk_schema_migrations version retry"))
}

/// `CREATE TABLE IF NOT EXISTS bookclerk_schema_migrations`.
#[doc(hidden)]
pub async fn ensure_schema_migrations(db: &DatabaseConnection) -> Result<()> {
    let mut delay_ms = 20u64;
    let mut last_err = None;
    for attempt in 0..8 {
        match bookclerk_db_exec::execute_canonical(db, SCHEMA_MIGRATIONS_DDL, [])
            .await
            .map_err(LibraryError::from_db_err)
        {
            Ok(_) => return Ok(()),
            Err(err)
                if attempt + 1 < 8
                    && matches!(
                        err,
                        LibraryError::Conflict(_) | LibraryError::Unavailable(_)
                    ) =>
            {
                last_err = Some(err);
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                delay_ms = delay_ms.saturating_mul(2).min(250);
            }
            Err(err) => return Err(err),
        }
    }
    match bookclerk_db_exec::execute_canonical(db, SCHEMA_MIGRATIONS_DDL, [])
        .await
        .map_err(LibraryError::from_db_err)
    {
        Ok(_) => Ok(()),
        Err(_) if last_err.is_some() => {
            // Peer created the table; a follow-up SELECT in the migrator confirms it.
            Ok(())
        }
        Err(err) => Err(err),
    }
}

/// Runs `stmts` as one generic atomic execute plan (version marker last).
#[doc(hidden)]
pub async fn run_atomic_ddl(
    db: &DatabaseConnection,
    operation_id: &str,
    stmts: Vec<String>,
) -> Result<()> {
    if stmts.is_empty() {
        return Ok(());
    }
    // Canonical pack + marker; `execute_typed_on` expands companions once.
    let req = ExecuteRequest {
        operation_id: operation_id.to_string(),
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
    execute_typed_on(db, &req, 0).await?;
    Ok(())
}

/// Loads `bookclerk_schema_migrations.version` rows.
async fn schema_versions_applied(db: &DatabaseConnection) -> Result<HashSet<i64>> {
    let rows = bookclerk_db_exec::query_canonical(
        db,
        &format!(
            "SELECT version FROM bookclerk_schema_migrations WHERE namespace = {}",
            sql_string_literal(BOOKCLERK_SCHEMA_NAMESPACE)
        ),
        std::iter::empty::<sea_orm::Value>(),
    )
    .await
    .map_err(LibraryError::Orm)?;
    Ok(rows.iter().filter_map(schema_migration_version).collect())
}

/// Executes one SQL string.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub async fn exec_sql(db: &DatabaseConnection, backend: DbBackend, sql: &str) -> Result<()> {
    db.execute_raw(Statement::from_string(backend, sql.to_string()))
        .await
        .map_err(LibraryError::from_db_err)?;
    Ok(())
}
