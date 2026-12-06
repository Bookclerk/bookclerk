//! PostgreSQL database plugin guest.

#![allow(clippy::missing_docs_in_private_items)]

use async_trait::async_trait;
use bookclerk_db_guest::{
    bootstrap_for, capabilities_for, guest_assert_restore_constraints,
    guest_assert_restore_constraints_on, guest_bootstrap, guest_capabilities,
    guest_drop_user_relations, guest_drop_user_relations_on, guest_execute_request,
    guest_execute_request_on, guest_execute_streamed_request, guest_execute_streamed_request_on,
    guest_export_identity, guest_export_identity_on, guest_import_identity,
    guest_import_identity_on, guest_list_user_relations, guest_list_user_relations_on,
    guest_prepare_unit_restore, guest_prepare_unit_restore_on, host_session, host_session_in_lanes,
    set_connection, ConnectionLanes, StagedUnit,
};
use bookclerk_plugin_abi::db::{connect_params_from_bindings, DbConnectParams};
use bookclerk_plugin_abi::HostAdapterDatabaseSession;
use bookclerk_plugin_sdk::database_adapter::plugin_error_from_engine;
use bookclerk_plugin_sdk::manifest_capabilities;
use bookclerk_plugin_sdk::{
    serve, AdapterDatabaseSession, BindingValues, Bindings, Database, Entrypoints, Invocation,
    PluginDescribe, PluginWorker, ScalarLimits, FEATURE_SCALAR_LIMITS, PRODUCT_API_VERSION,
};
use bookclerk_plugin_sdk::{
    AdapterExecuteRequest, DbBootstrap, DbCapabilities, DbIdentityHighWater, DbUnitHandle,
    ExecuteReply, ExecuteStream, PluginError, StagedUnitCommit,
};

async fn connect_from_bindings(values: &BindingValues) -> Result<(), PluginError> {
    let params = connect_params_from_bindings(values)?;
    let DbConnectParams::Postgres { url, .. } = params else {
        return Err(PluginError::invalid_params(
            "postgres guest received non-postgres database bindings",
        ));
    };
    let db = bookclerk_plugin_database_postgres::open(&url)
        .await
        .map_err(|e| PluginError::internal(e.to_string()))?;
    set_connection(db).await;
    Ok(())
}

fn postgres_url_from_values(values: &BindingValues) -> Result<String, PluginError> {
    let params = connect_params_from_bindings(values)?;
    let DbConnectParams::Postgres { url, .. } = params else {
        return Err(PluginError::invalid_params(
            "postgres guest received non-postgres database bindings",
        ));
    };
    Ok(url)
}

/// Opens a dedicated per-binding connection when the bindings target a named
/// plugin database binding; answers it with the URL that reaches the binding
/// database.
async fn binding_from_values(
    values: &BindingValues,
) -> Result<Option<(sea_orm::DatabaseConnection, String)>, PluginError> {
    let Ok(DbConnectParams::Postgres {
        url,
        binding: Some(binding),
        database,
        provision,
        ..
    }) = connect_params_from_bindings(values)
    else {
        return Ok(None);
    };
    let database = database.ok_or_else(|| {
        PluginError::invalid_params(format!(
            "database binding `{binding}` open is missing its database name"
        ))
    })?;
    let db = if provision {
        bookclerk_plugin_database_postgres::open_binding(&url, &database).await
    } else {
        bookclerk_plugin_database_postgres::open_binding_existing(&url, &database).await
    }
    .map_err(|e| PluginError::internal(format!("database binding `{binding}`: {e}")))?;
    let unit_url = bookclerk_plugin_database_postgres::postgres_url_with_database(&url, &database);
    Ok(Some((db, unit_url)))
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
        let admin_url = postgres_url_from_values(&values)?;
        let database: Box<dyn Database> =
            if let Some((conn, unit_url)) = binding_from_values(&values).await? {
                Box::new(PostgresDatabase {
                    lanes: ConnectionLanes::for_connection(&conn),
                    dedicated: Some(conn),
                    admin_url,
                    unit_url,
                })
            } else {
                connect_from_bindings(&values).await?;
                Box::new(PostgresDatabase {
                    lanes: ConnectionLanes::default(),
                    dedicated: None,
                    unit_url: admin_url.clone(),
                    admin_url,
                })
            };
        Ok(Entrypoints {
            database_adapter: Some(database),
            ..Entrypoints::default()
        })
    }
}

/// Postgres database factory: shared library pool, or a dedicated database
/// connection for named plugin database bindings.
struct PostgresDatabase {
    dedicated: Option<sea_orm::DatabaseConnection>,
    /// Lanes of the dedicated connection, shared by every session on it
    /// (empty for the library, whose lanes live in the guest session).
    lanes: ConnectionLanes,
    admin_url: String,
    /// URL that reaches this unit's database (library or binding).
    unit_url: String,
}

#[async_trait(?Send)]
impl Database for PostgresDatabase {
    async fn open_session(&self) -> Result<Box<dyn AdapterDatabaseSession>, PluginError> {
        Ok(Box::new(PostgresSession {
            dedicated: self.dedicated.clone(),
            lanes: self.lanes.clone(),
            unit_url: self.unit_url.clone(),
        }))
    }

    async fn drop_unit(&self, unit_ref: &str) -> Result<(), PluginError> {
        bookclerk_plugin_database_postgres::drop_binding(&self.admin_url, unit_ref)
            .await
            .map_err(|e| PluginError::internal(e.to_string()))
    }

    fn host_session(&self) -> Option<Box<dyn HostAdapterDatabaseSession>> {
        if let Some(conn) = &self.dedicated {
            return Some(Box::new(host_session_in_lanes(
                conn.clone(),
                self.lanes.clone(),
            )));
        }
        Some(Box::new(host_session()))
    }
}

struct PostgresSession {
    dedicated: Option<sea_orm::DatabaseConnection>,
    /// Lanes of the dedicated connection, shared with the database's other
    /// sessions on it.
    lanes: ConnectionLanes,
    /// URL that reaches this unit's database (library or binding).
    unit_url: String,
}

impl PostgresSession {
    /// The live connection of this unit: the binding's own, or the shared
    /// library connection.
    async fn live(&self) -> Result<sea_orm::DatabaseConnection, PluginError> {
        match &self.dedicated {
            Some(conn) => Ok(conn.clone()),
            None => bookclerk_db_guest::guest_connection()
                .await
                .map_err(PluginError::internal),
        }
    }
}

/// A staged restore of one unit in its own schema of the same database,
/// swapped in by renaming schemas inside one transaction.
struct PostgresStagedUnit {
    /// Live connection of the unit (runs the swap and the cleanup).
    live: sea_orm::DatabaseConnection,
    /// Connection whose search path is the staging schema only.
    conn: sea_orm::DatabaseConnection,
    /// Staging schema name.
    schema: String,
    /// Whether the unit is the host library.
    library: bool,
}

#[async_trait]
impl StagedUnit for PostgresStagedUnit {
    fn connection(&self) -> &sea_orm::DatabaseConnection {
        &self.conn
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
            live, conn, schema, ..
        } = *self;
        let _ = conn.close().await;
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
            live, conn, schema, ..
        } = *self;
        let _ = conn.close().await;
        bookclerk_plugin_database_postgres::drop_staged_schema(&live, &schema)
            .await
            .map_err(|err| plugin_error_from_engine(err.to_string()))
    }
}

#[async_trait(?Send)]
impl AdapterDatabaseSession for PostgresSession {
    async fn capabilities(&self) -> Result<DbCapabilities, PluginError> {
        match &self.dedicated {
            Some(conn) => Ok(capabilities_for(conn)),
            None => guest_capabilities().await,
        }
    }

    async fn bootstrap(&self) -> Result<DbBootstrap, PluginError> {
        match &self.dedicated {
            Some(conn) => Ok(bootstrap_for(conn)),
            None => guest_bootstrap().await,
        }
    }

    async fn execute(&self, request: AdapterExecuteRequest) -> Result<ExecuteReply, PluginError> {
        match &self.dedicated {
            Some(conn) => {
                let _lane = self.lanes.enter(request.request.deadline_unix_ms).await?;
                guest_execute_request_on(conn, request).await
            }
            None => guest_execute_request(request).await,
        }
    }

    async fn execute_streamed(
        &self,
        request: AdapterExecuteRequest,
    ) -> Result<ExecuteStream, PluginError> {
        match &self.dedicated {
            Some(conn) => {
                let _lane = self.lanes.enter(request.request.deadline_unix_ms).await?;
                guest_execute_streamed_request_on(conn, request).await
            }
            None => guest_execute_streamed_request(request).await,
        }
    }

    async fn export_identity(&self) -> Result<Vec<DbIdentityHighWater>, PluginError> {
        match &self.dedicated {
            Some(conn) => guest_export_identity_on(conn)
                .await
                .map_err(plugin_error_from_engine),
            None => guest_export_identity()
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn import_identity(&self, rows: &[DbIdentityHighWater]) -> Result<(), PluginError> {
        match &self.dedicated {
            Some(conn) => guest_import_identity_on(conn, rows)
                .await
                .map_err(plugin_error_from_engine),
            None => guest_import_identity(rows)
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn list_user_relations(&self) -> Result<Vec<String>, PluginError> {
        match &self.dedicated {
            Some(conn) => guest_list_user_relations_on(conn)
                .await
                .map_err(plugin_error_from_engine),
            None => guest_list_user_relations()
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn prepare_unit_restore(&self) -> Result<(), PluginError> {
        match &self.dedicated {
            Some(conn) => guest_prepare_unit_restore_on(conn)
                .await
                .map_err(plugin_error_from_engine),
            None => guest_prepare_unit_restore()
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn drop_user_relations(&self, names: &[String]) -> Result<(), PluginError> {
        match &self.dedicated {
            Some(conn) => guest_drop_user_relations_on(conn, names)
                .await
                .map_err(plugin_error_from_engine),
            None => guest_drop_user_relations(names)
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn assert_restore_constraints(&self) -> Result<(), PluginError> {
        match &self.dedicated {
            Some(conn) => guest_assert_restore_constraints_on(conn)
                .await
                .map_err(plugin_error_from_engine),
            None => guest_assert_restore_constraints()
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn open_read_view(&self) -> Result<DbUnitHandle, PluginError> {
        match &self.dedicated {
            Some(conn) => {
                bookclerk_db_guest::guest_open_read_view_in_lanes(conn.clone(), &self.lanes).await
            }
            None => bookclerk_db_guest::guest_open_read_view(None).await,
        }
    }

    async fn open_staged_unit(&self) -> Result<DbUnitHandle, PluginError> {
        let live = self.live().await?;
        let (schema, conn) =
            bookclerk_plugin_database_postgres::open_staged_schema(&live, &self.unit_url)
                .await
                .map_err(|err| plugin_error_from_engine(err.to_string()))?;
        let unit = PostgresStagedUnit {
            live,
            conn,
            schema,
            library: self.dedicated.is_none(),
        };
        Ok(bookclerk_db_guest::guest_register_staged_unit(Box::new(unit), true).await)
    }

    async fn execute_on_handle(
        &self,
        handle: &str,
        request: AdapterExecuteRequest,
    ) -> Result<ExecuteReply, PluginError> {
        bookclerk_db_guest::guest_execute_on_handle(handle, request).await
    }

    async fn export_handle_identity(
        &self,
        handle: &str,
    ) -> Result<Vec<DbIdentityHighWater>, PluginError> {
        bookclerk_db_guest::guest_export_handle_identity(handle).await
    }

    async fn import_handle_identity(
        &self,
        handle: &str,
        rows: &[DbIdentityHighWater],
    ) -> Result<(), PluginError> {
        bookclerk_db_guest::guest_import_handle_identity(handle, rows).await
    }

    async fn assert_handle_constraints(&self, handle: &str) -> Result<(), PluginError> {
        bookclerk_db_guest::guest_assert_handle_constraints(handle).await
    }

    async fn commit_staged_unit(&self, handle: &str) -> Result<StagedUnitCommit, PluginError> {
        bookclerk_db_guest::guest_commit_staged_unit(handle).await
    }

    async fn close_handle(&self, handle: &str) -> Result<(), PluginError> {
        bookclerk_db_guest::guest_close_handle(handle).await
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    serve(PostgresRoot).await?;
    Ok(())
}
