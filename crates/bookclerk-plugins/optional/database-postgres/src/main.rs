//! PostgreSQL database plugin guest.

#![allow(clippy::missing_docs_in_private_items)]

use async_trait::async_trait;
use bookclerk_db_guest::{
    guest_assert_restore_constraints, guest_assert_restore_constraints_on, guest_begin_transaction,
    guest_bootstrap, guest_capabilities, guest_commit_transaction, guest_drop_user_relations,
    guest_drop_user_relations_on, guest_execute_request, guest_execute_request_on,
    guest_execute_streamed_request, guest_execute_streamed_request_holding, guest_export_identity,
    guest_export_identity_on, guest_import_identity, guest_import_identity_on,
    guest_list_user_relations, guest_list_user_relations_on, guest_open_snapshot,
    guest_prepare_unit_restore, guest_prepare_unit_restore_on, guest_rollback_transaction,
    host_session, host_session_in_lanes, set_connection, HandleConnection, SessionScope,
    StagedUnit,
};
use bookclerk_plugin_abi::db::{
    connect_params_from_bindings, DbConnectParams, PostgresConnectionBudget,
};
use bookclerk_plugin_abi::{
    granted_lifetime, HostAdapterDatabaseSession, SnapshotOptions, TransactionOptions,
    DEFAULT_SNAPSHOT_MILLIS, DEFAULT_TRANSACTION_MILLIS, HOST_MAX_SNAPSHOT_MILLIS,
    HOST_MAX_TRANSACTION_MILLIS,
};
use bookclerk_plugin_database_postgres::{
    BindingLease, BindingPool, ConnectionBudget, MaintenanceConnection, Subscriptions,
    DEFAULT_APPLICATION_NAME,
};
use bookclerk_plugin_sdk::database_adapter::plugin_error_from_engine;
use bookclerk_plugin_sdk::manifest_capabilities;
use bookclerk_plugin_sdk::{
    serve, AdapterDatabaseSession, BindingValues, Bindings, Database, Entrypoints, Invocation,
    PluginDescribe, PluginWorker, ScalarLimits, FEATURE_SCALAR_LIMITS, PRODUCT_API_VERSION,
};
use bookclerk_plugin_sdk::{
    AdapterExecuteRequest, DbBootstrap, DbCapabilities, DbIdentityHighWater, DbNotifications,
    DbSubscriptionId, DbUnitHandle, ExecuteReply, ExecuteStream, PluginError, StagedUnitCommit,
    SubscriptionChannel,
};
use sea_orm::DbErr;
use std::sync::{Arc, OnceLock};

/// The process's connection budget, built from the first open's settings.
static BUDGET: OnceLock<Arc<ConnectionBudget>> = OnceLock::new();

/// The process's library subscriptions, made on the first library open
/// (one listener connection serves every library session).
static SUBSCRIPTIONS: OnceLock<Arc<Subscriptions>> = OnceLock::new();

/// The process's connection budget, built from `settings` on first use.
///
/// Every pool the guest opens shares one budget, so settings are fixed for
/// the process's life; a later open that carries different settings is
/// logged and served from the first budget (restart the host to change it).
///
/// # Errors
///
/// `invalid_params` when the first settings fail validation.
fn budget_for(settings: PostgresConnectionBudget) -> Result<Arc<ConnectionBudget>, PluginError> {
    budget_in(&BUDGET, settings)
}

/// [`budget_for`] over the cell `cell` holds the process's budget in.
///
/// # Errors
///
/// `invalid_params` when the first settings fail validation.
fn budget_in(
    cell: &OnceLock<Arc<ConnectionBudget>>,
    settings: PostgresConnectionBudget,
) -> Result<Arc<ConnectionBudget>, PluginError> {
    if let Some(budget) = cell.get() {
        static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        if *budget.settings() != settings
            && !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            tracing::warn!(
                plugin = "postgres",
                "connection budget settings changed; restart the host to apply them"
            );
        }
        return Ok(Arc::clone(budget));
    }
    let budget = ConnectionBudget::new(settings, DEFAULT_APPLICATION_NAME)
        .map_err(|err| PluginError::invalid_params(err.to_string()))?;
    Ok(Arc::clone(cell.get_or_init(|| budget)))
}

/// Maps an engine error to a plugin error: running out of connections or
/// budget room is `unavailable` (retry later), anything else `internal`.
fn engine_error(context: &str, err: DbErr) -> PluginError {
    match err {
        DbErr::ConnectionAcquire(_) => PluginError::unavailable(format!(
            "{context}: no PostgreSQL connection became free in time ({err}); \
             see [database.postgres.connections]"
        )),
        other => PluginError::internal(format!("{context}: {other}")),
    }
}

/// The Postgres connect params of a `databaseAdapter` open.
fn postgres_params(values: &BindingValues) -> Result<PostgresParams, PluginError> {
    let DbConnectParams::Postgres {
        url,
        binding,
        database,
        provision,
        connections,
        ..
    } = connect_params_from_bindings(values)?
    else {
        return Err(PluginError::invalid_params(
            "postgres guest received non-postgres database bindings",
        ));
    };
    Ok(PostgresParams {
        url,
        binding,
        database,
        provision,
        budget: budget_for(connections)?,
    })
}

/// Decoded Postgres connect params.
struct PostgresParams {
    /// Server URL (library database).
    url: String,
    /// Named plugin database binding this open serves, if any.
    binding: Option<String>,
    /// The binding's database name.
    database: Option<String>,
    /// Whether a missing binding database is created.
    provision: bool,
    /// The process's connection budget.
    budget: Arc<ConnectionBudget>,
}

/// Opens the binding's pool when the params target a named plugin database
/// binding; answers it with the URL that reaches the binding database.
async fn binding_from_params(
    params: &PostgresParams,
) -> Result<Option<(BindingPool, String)>, PluginError> {
    let Some(binding) = &params.binding else {
        return Ok(None);
    };
    let database = params.database.as_deref().ok_or_else(|| {
        PluginError::invalid_params(format!(
            "database binding `{binding}` open is missing its database name"
        ))
    })?;
    let pool = if params.provision {
        bookclerk_plugin_database_postgres::open_binding(&params.budget, &params.url, database)
            .await
    } else {
        bookclerk_plugin_database_postgres::open_binding_existing(
            &params.budget,
            &params.url,
            database,
        )
        .await
    }
    .map_err(|e| engine_error(&format!("database binding `{binding}`"), e))?;
    let unit_url =
        bookclerk_plugin_database_postgres::postgres_url_with_database(&params.url, database);
    Ok(Some((pool, unit_url)))
}

/// Database guest that opens a Postgres URL and serves typed adapter RPC.
struct PostgresRoot;

#[async_trait(?Send)]
impl PluginWorker for PostgresRoot {
    async fn describe(&self) -> Result<PluginDescribe, PluginError> {
        Ok(PluginDescribe {
            api_version: PRODUCT_API_VERSION,
            id: "postgres".into(),
            display_name: Some("PostgreSQL".into()),
            rpc_features: vec![FEATURE_SCALAR_LIMITS.into()],
            scalar_limits: ScalarLimits::default().into(),
            capabilities: manifest_capabilities(include_str!("../plugin.toml"))?,
            sort_key: 5,
            ..PluginDescribe::default()
        })
    }

    async fn open(
        &self,
        _invocation: Invocation,
        bindings: Bindings,
    ) -> Result<Entrypoints, PluginError> {
        let values = bindings.values();
        let params = postgres_params(&values)?;
        let budget = Arc::clone(&params.budget);
        let admin_url = params.url.clone();
        let database: Box<dyn Database> =
            if let Some((pool, unit_url)) = binding_from_params(&params).await? {
                Box::new(PostgresDatabase {
                    dedicated: Some(pool),
                    budget,
                    admin_url,
                    unit_url,
                    subscriptions: None,
                })
            } else {
                let db = bookclerk_plugin_database_postgres::open(&budget, &params.url)
                    .await
                    .map_err(|e| engine_error("library database", e))?;
                set_connection(db).await;
                let subscriptions = Arc::clone(SUBSCRIPTIONS.get_or_init(|| {
                    Arc::new(Subscriptions::new(Arc::clone(&budget), admin_url.clone()))
                }));
                Box::new(PostgresDatabase {
                    dedicated: None,
                    budget,
                    unit_url: admin_url.clone(),
                    admin_url,
                    subscriptions: Some(subscriptions),
                })
            };
        Ok(Entrypoints {
            database_adapter: Some(database),
            ..Entrypoints::default()
        })
    }
}

/// Postgres database factory: shared library pool, or a budgeted pool of
/// its own for a named plugin database binding.
struct PostgresDatabase {
    /// The binding's pool (`None` for the library).
    dedicated: Option<BindingPool>,
    /// The process's connection budget.
    budget: Arc<ConnectionBudget>,
    admin_url: String,
    /// URL that reaches this unit's database (library or binding).
    unit_url: String,
    /// Commit-hint subscriptions (`None` for a binding: no host worker
    /// waits on a binding's tables).
    subscriptions: Option<Arc<Subscriptions>>,
}

#[async_trait(?Send)]
impl Database for PostgresDatabase {
    async fn open_session(&self) -> Result<Box<dyn AdapterDatabaseSession>, PluginError> {
        Ok(Box::new(PostgresSession {
            dedicated: self.dedicated.clone(),
            budget: Arc::clone(&self.budget),
            unit_url: self.unit_url.clone(),
            scope: SessionScope::new(),
            subscriptions: self.subscriptions.clone(),
        }))
    }

    async fn drop_unit(&self, unit_ref: &str) -> Result<(), PluginError> {
        bookclerk_plugin_database_postgres::drop_binding(&self.budget, &self.admin_url, unit_ref)
            .await
            .map_err(|e| engine_error("drop plugin database", e))
    }

    fn host_session(&self) -> Option<Box<dyn HostAdapterDatabaseSession>> {
        if let Some(pool) = &self.dedicated {
            return Some(Box::new(BindingHostSession {
                pool: pool.clone(),
                budget: Arc::clone(&self.budget),
            }));
        }
        Some(Box::new(host_session()))
    }
}

/// Host envelope session of a binding: leases the binding's pool per call so
/// the pool can close while idle.
struct BindingHostSession {
    /// The binding's pool.
    pool: BindingPool,
    /// The process's connection budget.
    budget: Arc<ConnectionBudget>,
}

#[async_trait(?Send)]
impl HostAdapterDatabaseSession for BindingHostSession {
    async fn execute(&self, request: AdapterExecuteRequest) -> Result<ExecuteReply, PluginError> {
        let lease = lease(&self.pool, &self.budget, request.request.deadline_unix_ms).await?;
        host_session_in_lanes(lease.connection().clone(), lease.lanes().clone())
            .execute(request)
            .await
    }
}

/// Leases `pool`, waiting no later than `deadline_unix_ms` (`0` for none)
/// or the budget's acquire timeout.
///
/// # Errors
///
/// `unavailable` when the pool cannot open in time; `internal` when it
/// fails to connect.
async fn lease(
    pool: &BindingPool,
    budget: &ConnectionBudget,
    deadline_unix_ms: u64,
) -> Result<BindingLease, PluginError> {
    pool.lease(budget.deadline(deadline_unix_ms))
        .await
        .map_err(|e| engine_error("plugin database binding", e))
}

struct PostgresSession {
    /// The binding's pool (`None` for the library).
    dedicated: Option<BindingPool>,
    /// The process's connection budget.
    budget: Arc<ConnectionBudget>,
    /// URL that reaches this unit's database (library or binding).
    unit_url: String,
    /// The handles this session opened; dropping it rolls back and closes
    /// every one still open.
    scope: SessionScope,
    /// Commit-hint subscriptions (`None` for a binding).
    subscriptions: Option<Arc<Subscriptions>>,
}

impl PostgresSession {
    /// The library's subscriptions.
    ///
    /// # Errors
    ///
    /// `unsupported` on a binding session.
    fn subscriptions(&self) -> Result<&Subscriptions, PluginError> {
        self.subscriptions.as_deref().ok_or_else(|| {
            PluginError::unsupported("subscriptions are served on the library session only")
        })
    }

    /// A lease on the binding's pool, or `None` for the library.
    ///
    /// # Errors
    ///
    /// `invalid_params` once the session is closed, and the lease's error.
    async fn binding(&self, deadline_unix_ms: u64) -> Result<Option<BindingLease>, PluginError> {
        self.scope.ensure_open()?;
        match &self.dedicated {
            Some(pool) => Ok(Some(lease(pool, &self.budget, deadline_unix_ms).await?)),
            None => Ok(None),
        }
    }

    /// A lease on the binding's pool taken within a handle's granted
    /// lifetime, and the lifetime still left once it is held.
    ///
    /// The lifetime starts when the begin is received, so a cold binding's
    /// pool wait spends it rather than starting a fresh clock (the handle
    /// helper's own clock starts from the remainder).
    ///
    /// # Arguments
    ///
    /// * `requested_ms`, `default_ms`, `max_ms` - As for
    ///   [`granted_lifetime`].
    ///
    /// # Errors
    ///
    /// The lease's error, or `deadline_exceeded` when the wait used the
    /// whole lifetime.
    async fn binding_within(
        &self,
        requested_ms: u32,
        default_ms: u32,
        max_ms: u32,
    ) -> Result<(Option<BindingLease>, u32), PluginError> {
        self.scope.ensure_open()?;
        let lifetime = granted_lifetime(requested_ms, default_ms, max_ms);
        let deadline = tokio::time::Instant::now() + lifetime;
        let now_unix_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0);
        let lifetime_ms = u64::try_from(lifetime.as_millis()).unwrap_or(u64::MAX);
        let lease = self
            .binding(now_unix_ms.saturating_add(lifetime_ms).max(1))
            .await?;
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return Err(PluginError::deadline_exceeded(
                "no binding connection freed up within the handle's lifetime",
            ));
        }
        let left_ms = u32::try_from(left.as_millis()).unwrap_or(u32::MAX).max(1);
        Ok((lease, left_ms))
    }
}

/// A staged restore of one unit in its own schema of the same database,
/// swapped in by renaming schemas inside one transaction.
struct PostgresStagedUnit {
    /// Live connection of the unit (runs the swap and the cleanup).
    live: sea_orm::DatabaseConnection,
    /// Keeps a binding's pool open while the restore is staged (`None` for
    /// the library).
    _lease: Option<BindingLease>,
    /// Maintenance connection whose search path is the staging schema only.
    conn: MaintenanceConnection,
    /// Staging schema name.
    schema: String,
    /// Whether the unit is the host library.
    library: bool,
}

#[async_trait]
impl StagedUnit for PostgresStagedUnit {
    fn connection(&self) -> &sea_orm::DatabaseConnection {
        self.conn.connection()
    }

    fn is_library(&self) -> bool {
        self.library
    }

    async fn assert_constraints(&self) -> Result<(), PluginError> {
        // Constraints are immediate: every batch that loaded rows was
        // checked when it committed.
        Ok(())
    }

    async fn commit(self: Box<Self>) -> Result<StagedUnitCommit, PluginError> {
        let Self {
            live,
            conn,
            schema,
            _lease,
            ..
        } = *self;
        conn.close().await;
        if let Err(err) =
            bookclerk_plugin_database_postgres::swap_in_staged_schema(&live, &schema).await
        {
            let _ = bookclerk_plugin_database_postgres::drop_staged_schema(&live, &schema).await;
            return Err(plugin_error_from_engine(err.to_string()));
        }
        Ok(StagedUnitCommit::default())
    }

    async fn discard(self: Box<Self>) -> Result<(), PluginError> {
        let Self {
            live,
            conn,
            schema,
            _lease,
            ..
        } = *self;
        conn.close().await;
        bookclerk_plugin_database_postgres::drop_staged_schema(&live, &schema)
            .await
            .map_err(|err| plugin_error_from_engine(err.to_string()))
    }
}

#[async_trait(?Send)]
impl AdapterDatabaseSession for PostgresSession {
    async fn capabilities(&self) -> Result<DbCapabilities, PluginError> {
        self.scope.ensure_open()?;
        // A binding's answer depends only on the engine, so it needs no
        // connection (and must not reopen an idle pool).
        match &self.dedicated {
            Some(_) => Ok(DbCapabilities::advertised_postgres()),
            None => {
                let mut caps = guest_capabilities().await?;
                caps.native_subscriptions = self
                    .subscriptions
                    .as_deref()
                    .is_some_and(Subscriptions::available);
                Ok(caps)
            }
        }
    }

    async fn bootstrap(&self) -> Result<DbBootstrap, PluginError> {
        self.scope.ensure_open()?;
        match &self.dedicated {
            Some(_) => Ok(DbBootstrap::postgres()),
            None => guest_bootstrap().await,
        }
    }

    async fn execute(&self, request: AdapterExecuteRequest) -> Result<ExecuteReply, PluginError> {
        let deadline = request.request.deadline_unix_ms;
        match self.binding(deadline).await? {
            Some(lease) => {
                let _lane = lease.lanes().enter(deadline).await?;
                guest_execute_request_on(lease.connection(), request).await
            }
            None => guest_execute_request(request).await,
        }
    }

    async fn execute_streamed(
        &self,
        request: AdapterExecuteRequest,
    ) -> Result<ExecuteStream, PluginError> {
        let deadline = request.request.deadline_unix_ms;
        match self.binding(deadline).await? {
            Some(lease) => {
                let lane = lease.lanes().enter(deadline).await?;
                let conn = lease.connection().clone();
                // A read streams after this returns: its task keeps the
                // lease (so eviction cannot close the pool under it) and
                // the lane until its transaction ends.
                guest_execute_streamed_request_holding(&conn, request, (lease, lane)).await
            }
            None => guest_execute_streamed_request(request).await,
        }
    }

    async fn export_identity(&self) -> Result<Vec<DbIdentityHighWater>, PluginError> {
        match self.binding(0).await? {
            Some(lease) => guest_export_identity_on(lease.connection())
                .await
                .map_err(plugin_error_from_engine),
            None => guest_export_identity()
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn import_identity(&self, rows: &[DbIdentityHighWater]) -> Result<(), PluginError> {
        match self.binding(0).await? {
            Some(lease) => guest_import_identity_on(lease.connection(), rows)
                .await
                .map_err(plugin_error_from_engine),
            None => guest_import_identity(rows)
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn list_user_relations(&self) -> Result<Vec<String>, PluginError> {
        match self.binding(0).await? {
            Some(lease) => guest_list_user_relations_on(lease.connection())
                .await
                .map_err(plugin_error_from_engine),
            None => guest_list_user_relations()
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn prepare_unit_restore(&self) -> Result<(), PluginError> {
        match self.binding(0).await? {
            Some(lease) => guest_prepare_unit_restore_on(lease.connection())
                .await
                .map_err(plugin_error_from_engine),
            None => guest_prepare_unit_restore()
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn drop_user_relations(&self, names: &[String]) -> Result<(), PluginError> {
        match self.binding(0).await? {
            Some(lease) => guest_drop_user_relations_on(lease.connection(), names)
                .await
                .map_err(plugin_error_from_engine),
            None => guest_drop_user_relations(names)
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn assert_restore_constraints(&self) -> Result<(), PluginError> {
        match self.binding(0).await? {
            Some(lease) => guest_assert_restore_constraints_on(lease.connection())
                .await
                .map_err(plugin_error_from_engine),
            None => guest_assert_restore_constraints()
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn open_read_view(&self) -> Result<DbUnitHandle, PluginError> {
        match self.binding(0).await? {
            // The view's transaction keeps a connection checked out, which
            // keeps the pool open after this lease ends.
            Some(lease) => {
                bookclerk_db_guest::guest_open_read_view_in_lanes(
                    &self.scope,
                    lease.connection().clone(),
                    lease.lanes(),
                )
                .await
            }
            None => bookclerk_db_guest::guest_open_read_view(&self.scope, None).await,
        }
    }

    async fn open_staged_unit(&self) -> Result<DbUnitHandle, PluginError> {
        let lease = self.binding(0).await?;
        let live = match &lease {
            Some(lease) => lease.connection().clone(),
            None => bookclerk_db_guest::guest_connection()
                .await
                .map_err(PluginError::internal)?,
        };
        let (schema, conn) = bookclerk_plugin_database_postgres::open_staged_schema(
            &self.budget,
            &live,
            &self.unit_url,
        )
        .await
        .map_err(|err| match err {
            DbErr::ConnectionAcquire(_) => engine_error("staged restore", err),
            other => plugin_error_from_engine(other.to_string()),
        })?;
        let unit = PostgresStagedUnit {
            live,
            library: lease.is_none(),
            _lease: lease,
            conn,
            schema,
        };
        bookclerk_db_guest::guest_register_staged_unit(&self.scope, Box::new(unit), true).await
    }

    async fn execute_on_handle(
        &self,
        handle: &str,
        request: AdapterExecuteRequest,
    ) -> Result<ExecuteReply, PluginError> {
        bookclerk_db_guest::guest_execute_on_handle(&self.scope, handle, request).await
    }

    async fn export_handle_identity(
        &self,
        handle: &str,
    ) -> Result<Vec<DbIdentityHighWater>, PluginError> {
        bookclerk_db_guest::guest_export_handle_identity(&self.scope, handle).await
    }

    async fn import_handle_identity(
        &self,
        handle: &str,
        rows: &[DbIdentityHighWater],
    ) -> Result<(), PluginError> {
        bookclerk_db_guest::guest_import_handle_identity(&self.scope, handle, rows).await
    }

    async fn assert_handle_constraints(&self, handle: &str) -> Result<(), PluginError> {
        bookclerk_db_guest::guest_assert_handle_constraints(&self.scope, handle).await
    }

    async fn commit_staged_unit(&self, handle: &str) -> Result<StagedUnitCommit, PluginError> {
        bookclerk_db_guest::guest_commit_staged_unit(&self.scope, handle).await
    }

    async fn close_handle(&self, handle: &str) -> Result<(), PluginError> {
        bookclerk_db_guest::guest_close_handle(&self.scope, handle).await
    }

    async fn open_snapshot(&self, options: SnapshotOptions) -> Result<DbUnitHandle, PluginError> {
        // An open handle keeps a connection checked out, which keeps a
        // binding's pool open after this lease ends.
        let (lease, left_ms) = self
            .binding_within(
                options.lifetime_ms,
                DEFAULT_SNAPSHOT_MILLIS,
                HOST_MAX_SNAPSHOT_MILLIS,
            )
            .await?;
        let options = SnapshotOptions {
            lifetime_ms: left_ms,
        };
        match lease {
            Some(lease) => {
                let on = HandleConnection::Binding(lease.connection(), lease.lanes());
                guest_open_snapshot(&self.scope, on, options).await
            }
            None => guest_open_snapshot(&self.scope, HandleConnection::Library, options).await,
        }
    }

    async fn begin_transaction(
        &self,
        options: TransactionOptions,
    ) -> Result<DbUnitHandle, PluginError> {
        let (lease, left_ms) = self
            .binding_within(
                options.lifetime_ms,
                DEFAULT_TRANSACTION_MILLIS,
                HOST_MAX_TRANSACTION_MILLIS,
            )
            .await?;
        let options = TransactionOptions {
            lifetime_ms: left_ms,
            ..options
        };
        match lease {
            Some(lease) => {
                let on = HandleConnection::Binding(lease.connection(), lease.lanes());
                guest_begin_transaction(&self.scope, on, options).await
            }
            None => guest_begin_transaction(&self.scope, HandleConnection::Library, options).await,
        }
    }

    async fn commit_transaction(&self, handle: &str) -> Result<(), PluginError> {
        guest_commit_transaction(&self.scope, handle).await
    }

    async fn rollback_transaction(&self, handle: &str) -> Result<(), PluginError> {
        guest_rollback_transaction(&self.scope, handle).await
    }

    async fn close(&self) -> Result<(), PluginError> {
        // Ends every handle now; a caller that keeps the capability cannot
        // commit a pending write or open another handle afterwards.
        self.scope.close().await;
        Ok(())
    }

    async fn subscribe(
        &self,
        channels: &[SubscriptionChannel],
    ) -> Result<DbSubscriptionId, PluginError> {
        self.subscriptions()?.subscribe(channels).await
    }

    async fn await_notifications(
        &self,
        subscription: &DbSubscriptionId,
        wait_ms: u32,
    ) -> Result<DbNotifications, PluginError> {
        self.subscriptions()?
            .wait(
                subscription,
                std::time::Duration::from_millis(u64::from(wait_ms)),
            )
            .await
    }

    async fn unsubscribe(&self, subscription: &DbSubscriptionId) -> Result<(), PluginError> {
        self.subscriptions()?.unsubscribe(subscription);
        Ok(())
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    serve(PostgresRoot).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_plugin_abi::db::binding_values_from_params;
    use bookclerk_plugin_abi::{ExecuteRequest, GuestReceiptPersist, PluginErrorCode};
    use sea_orm::ConnAcquireErr;

    /// A server nothing listens on.
    const UNREACHABLE: &str = "postgres://bc@127.0.0.1:1/none";

    /// A budget whose library takes every connection, so a binding pool
    /// fails to open at once without touching the network.
    fn full_budget() -> Arc<ConnectionBudget> {
        ConnectionBudget::new(
            PostgresConnectionBudget {
                max: 2,
                library: 2,
                maintenance: 0,
                listener: 0,
                ..PostgresConnectionBudget::default()
            },
            DEFAULT_APPLICATION_NAME,
        )
        .expect("valid budget")
    }

    /// Connect params for `binding` at the unreachable server.
    fn params(binding: Option<&str>, database: Option<&str>) -> DbConnectParams {
        DbConnectParams::Postgres {
            plugin_data_dir: "/tmp/pg".into(),
            url: UNREACHABLE.into(),
            binding: binding.map(Into::into),
            database: database.map(Into::into),
            provision: true,
            connections: PostgresConnectionBudget::default(),
        }
    }

    #[test]
    fn the_first_budget_serves_the_process_and_later_settings_are_ignored() {
        let cell = OnceLock::new();
        let invalid = PostgresConnectionBudget {
            library: 0,
            ..PostgresConnectionBudget::default()
        };
        let err = budget_in(&cell, invalid).unwrap_err();
        assert_eq!(err.code, PluginErrorCode::InvalidParams);
        let first = budget_in(&cell, PostgresConnectionBudget::default()).expect("first");
        let other = PostgresConnectionBudget {
            max: 30,
            ..PostgresConnectionBudget::default()
        };
        let later = budget_in(&cell, other).expect("later");
        assert!(Arc::ptr_eq(&first, &later));
        assert_eq!(later.settings().max, 20);
        assert!(Arc::ptr_eq(
            &budget_for(PostgresConnectionBudget::default()).expect("process"),
            &budget_for(other).expect("process again"),
        ));
    }

    #[test]
    fn running_out_of_connections_is_unavailable_and_other_errors_internal() {
        let busy = engine_error("x", DbErr::ConnectionAcquire(ConnAcquireErr::Timeout));
        assert_eq!(busy.code, PluginErrorCode::Unavailable);
        assert!(busy.message.contains("[database.postgres.connections]"));
        let other = engine_error("x", DbErr::Custom("boom".into()));
        assert_eq!(other.code, PluginErrorCode::Internal);
        assert!(other.message.contains("x: "), "{}", other.message);
    }

    #[tokio::test]
    async fn connect_params_decode_into_a_binding_or_the_library() {
        let values = binding_values_from_params(&params(None, None)).expect("values");
        let library = postgres_params(&values).expect("library params");
        assert!(binding_from_params(&library)
            .await
            .expect("no binding")
            .is_none());

        let values = binding_values_from_params(&params(Some("cache"), None)).expect("values");
        let missing = postgres_params(&values).expect("params");
        let err = binding_from_params(&missing).await.unwrap_err();
        assert!(
            err.message.contains("missing its database name"),
            "{}",
            err.message
        );

        for provision in [true, false] {
            let mut unsafe_name = postgres_params(
                &binding_values_from_params(&params(Some("cache"), Some("a;b"))).expect("values"),
            )
            .expect("params");
            unsafe_name.provision = provision;
            let err = binding_from_params(&unsafe_name).await.unwrap_err();
            assert!(
                err.message.contains("database binding `cache`"),
                "{}",
                err.message
            );
        }

        let sqlite = DbConnectParams::Sqlite {
            plugin_data_dir: "/tmp/s".into(),
            sqlite_path: None,
            binding: None,
            provision: true,
        };
        let values = binding_values_from_params(&sqlite).expect("values");
        let err = postgres_params(&values).map(|_| ()).unwrap_err();
        assert_eq!(err.code, PluginErrorCode::InvalidParams);
    }

    #[tokio::test]
    async fn a_binding_that_cannot_open_fails_every_call_without_a_connection() {
        let budget = full_budget();
        let pool = budget.binding(UNREACHABLE.into());
        let database = PostgresDatabase {
            dedicated: Some(pool.clone()),
            budget: Arc::clone(&budget),
            admin_url: UNREACHABLE.into(),
            unit_url: UNREACHABLE.into(),
            subscriptions: None,
        };
        let err = database.drop_unit("a;b").await.unwrap_err();
        assert!(
            err.message.contains("drop plugin database"),
            "{}",
            err.message
        );

        let host = database.host_session().expect("binding host session");
        let request = || {
            AdapterExecuteRequest::new(ExecuteRequest::default(), GuestReceiptPersist::default())
        };
        let refused = |err: PluginError| {
            assert_eq!(err.code, PluginErrorCode::Internal, "{}", err.message);
            assert!(
                err.message.contains("plugin database binding"),
                "{}",
                err.message
            );
        };
        refused(host.execute(request()).await.unwrap_err());

        let session = database.open_session().await.expect("session");
        assert_eq!(
            session.capabilities().await.expect("static"),
            DbCapabilities::advertised_postgres()
        );
        assert_eq!(
            session.bootstrap().await.expect("static"),
            DbBootstrap::postgres()
        );
        refused(session.execute(request()).await.unwrap_err());
        let Err(err) = session.execute_streamed(request()).await else {
            panic!("a streamed execute needs the pool");
        };
        refused(err);
        refused(session.export_identity().await.unwrap_err());
        refused(session.import_identity(&[]).await.unwrap_err());
        refused(session.list_user_relations().await.unwrap_err());
        refused(session.prepare_unit_restore().await.unwrap_err());
        refused(session.drop_user_relations(&[]).await.unwrap_err());
        refused(session.assert_restore_constraints().await.unwrap_err());
        refused(session.open_read_view().await.unwrap_err());
        refused(session.open_staged_unit().await.unwrap_err());
        // A binding serves no subscriptions.
        let channel = SubscriptionChannel::parse("jobs").expect("channel");
        let id = DbSubscriptionId("x".into());
        for err in [
            session.subscribe(&[channel]).await.unwrap_err(),
            session.await_notifications(&id, 0).await.unwrap_err(),
            session.unsubscribe(&id).await.unwrap_err(),
        ] {
            assert_eq!(err.code, PluginErrorCode::Unsupported, "{}", err.message);
        }
    }
}
