//! Database factory for the platform SQLite guest.

#![allow(
    clippy::missing_docs_in_private_items,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc
)]

use async_trait::async_trait;
use bookclerk_db_guest::{
    bootstrap_for, capabilities_for, guest_assert_restore_constraints,
    guest_assert_restore_constraints_on, guest_begin_transaction, guest_bootstrap,
    guest_capabilities, guest_commit_transaction, guest_drop_user_relations,
    guest_drop_user_relations_on, guest_execute_request, guest_execute_request_on,
    guest_execute_streamed_request, guest_execute_streamed_request_on, guest_export_identity,
    guest_export_identity_on, guest_import_identity, guest_import_identity_on,
    guest_list_user_relations, guest_list_user_relations_on, guest_open_snapshot,
    guest_prepare_unit_restore, guest_prepare_unit_restore_on, guest_rollback_transaction,
    host_session, host_session_on, set_connection, ConnectionLanes, HandleConnection, SessionScope,
    StagedUnit,
};
use bookclerk_plugin_abi::db::{connect_params_from_bindings, DbConnectParams};
use bookclerk_plugin_abi::HostAdapterDatabaseSession;
use bookclerk_plugin_abi::{SnapshotOptions, TransactionOptions};
use bookclerk_plugin_sdk::database_adapter::plugin_error_from_engine;
use bookclerk_plugin_sdk::manifest_capabilities;
use bookclerk_plugin_sdk::{
    AdapterDatabaseSession, BindingValues, Bindings, Database, Entrypoints, Invocation,
    PluginDescribe, PluginWorker, ScalarLimits, FEATURE_SCALAR_LIMITS, PRODUCT_API_VERSION,
};
use bookclerk_plugin_sdk::{
    AdapterExecuteRequest, DbBootstrap, DbCapabilities, DbIdentityHighWater, DbUnitHandle,
    ExecuteReply, ExecuteStream, PluginError, StagedUnitCommit,
};
use sea_orm::DatabaseConnection;
use std::path::PathBuf;

use crate::ID;

type Result<T> = std::result::Result<T, PluginError>;

/// Root capability for the platform SQLite database guest.
pub struct SqliteRoot;

#[async_trait(?Send)]
impl PluginWorker for SqliteRoot {
    async fn describe(&self) -> Result<PluginDescribe> {
        Ok(PluginDescribe {
            api_version: PRODUCT_API_VERSION,
            id: ID.into(),
            display_name: Some("SQLite".into()),
            rpc_features: vec![FEATURE_SCALAR_LIMITS.into()],
            scalar_limits: ScalarLimits::default().into(),
            capabilities: manifest_capabilities(include_str!("../plugin.toml"))?,
            ..PluginDescribe::default()
        })
    }

    async fn open(&self, _invocation: Invocation, bindings: Bindings) -> Result<Entrypoints> {
        let values = bindings.values();
        let database: Box<dyn Database> = if let Some(binding) = binding_open(&values) {
            let conn = open_binding_connection(&binding).await?;
            Box::new(SqliteDatabase {
                dedicated: Some(conn),
                unit_path: Some(PathBuf::from(&binding.sqlite_path)),
            })
        } else {
            let unit_path = connect_from_bindings(&values).await?;
            Box::new(SqliteDatabase {
                dedicated: None,
                unit_path,
            })
        };
        Ok(Entrypoints {
            database_adapter: Some(database),
            ..Entrypoints::default()
        })
    }
}

/// Per-binding open parsed from host-private connect params, if any.
struct BindingOpen {
    /// Binding name (used in operator-facing errors only).
    binding: String,
    /// Dedicated database file for this binding.
    sqlite_path: String,
    /// When false, refuse to create a missing file (backup capture).
    provision: bool,
}

/// Returns the binding-open parameters when the bindings target a named
/// plugin database binding.
fn binding_open(values: &BindingValues) -> Option<BindingOpen> {
    let DbConnectParams::Sqlite {
        sqlite_path,
        binding: Some(binding),
        provision,
        ..
    } = connect_params_from_bindings(values).ok()?
    else {
        return None;
    };
    Some(BindingOpen {
        binding,
        sqlite_path: sqlite_path.unwrap_or_default(),
        provision,
    })
}

/// Opens the dedicated per-binding database file, creating parent dirs.
///
/// The spawn `BOOKCLERK_SQLITE_PATH` override never applies here: bindings
/// are isolated files, not the shared library database.
async fn open_binding_connection(open: &BindingOpen) -> Result<DatabaseConnection> {
    if open.sqlite_path.is_empty() {
        return Err(PluginError::invalid_params(format!(
            "database binding `{}` open is missing sqlitePath",
            open.binding
        )));
    }
    let path = std::path::Path::new(&open.sqlite_path);
    if !open.provision && !path.is_file() {
        return Err(PluginError::invalid_params(format!(
            "database binding `{}` file does not exist (lookup-only; will not provision)",
            open.binding
        )));
    }
    if open.provision {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                PluginError::internal(format!(
                    "database binding `{}` directory: {e}",
                    open.binding
                ))
            })?;
        }
    }
    crate::open(path)
        .await
        .map_err(|e| PluginError::internal(format!("database binding `{}`: {e}", open.binding)))
}

/// Opens the shared library connection from the bindings (or the spawn
/// overrides) and returns the library file it opened.
///
/// A migration preview opens its source read-only and answers `None`: a
/// preview never restores, so it has no unit to stage beside.
async fn connect_from_bindings(values: &BindingValues) -> Result<Option<PathBuf>> {
    if let Some(path) = std::env::var_os(bookclerk_plugin_abi::SQLITE_PREVIEW_PATH_ENV) {
        let path = std::path::Path::new(&path);
        if !path.is_file() {
            return Err(PluginError::not_found(
                "SQLite migration preview source does not exist",
            ));
        }
        crate::sqlite::preview_source_is_readable(path).map_err(PluginError::internal)?;
        let db = crate::sqlite::open_preview(path)
            .await
            .map_err(|e| PluginError::internal(e.to_string()))?;
        set_connection(db).await;
        return Ok(None);
    }
    let path = std::env::var("BOOKCLERK_SQLITE_PATH")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            connect_params_from_bindings(values)
                .ok()
                .and_then(|params| {
                    let DbConnectParams::Sqlite { sqlite_path, .. } = params else {
                        return None;
                    };
                    sqlite_path
                })
        })
        .unwrap_or_default();
    if path.is_empty() {
        return Err(PluginError::internal(
            "sqlite database path missing (BOOKCLERK_SQLITE_PATH or bindings sqlitePath)",
        ));
    }
    let db = crate::open(std::path::Path::new(&path))
        .await
        .map_err(|e| PluginError::internal(e.to_string()))?;
    set_connection(db).await;
    Ok(Some(PathBuf::from(path)))
}

/// The adapter a plugin database binding gets, on its own connection.
///
/// This is the `databaseAdapter` entrypoint the guest serves for a binding
/// open, without the RPC transport, so a test can run the adapter
/// conformance suite (`bookclerk-db-testkit`) on it in process.
#[must_use]
pub fn binding_database(conn: DatabaseConnection) -> Box<dyn Database> {
    Box::new(SqliteDatabase {
        dedicated: Some(conn),
        unit_path: None,
    })
}

/// [`binding_database`] for a binding stored in the file at `path`, so the
/// adapter can also stage and swap in a restore of it.
#[must_use]
pub fn binding_database_at(conn: DatabaseConnection, path: PathBuf) -> Box<dyn Database> {
    Box::new(SqliteDatabase {
        dedicated: Some(conn),
        unit_path: Some(path),
    })
}

/// SQLite database factory: shared library connection, or a dedicated
/// per-binding connection for named plugin database bindings.
struct SqliteDatabase {
    /// Dedicated connection for a binding open; `None` = shared library.
    dedicated: Option<DatabaseConnection>,
    /// File that holds this unit; `None` for a migration preview or an
    /// in-memory database, which cannot be restored into.
    unit_path: Option<PathBuf>,
}

#[async_trait(?Send)]
impl Database for SqliteDatabase {
    async fn open_session(&self) -> Result<Box<dyn AdapterDatabaseSession>> {
        Ok(Box::new(SqliteSession {
            dedicated: self.dedicated.clone(),
            unit_path: self.unit_path.clone(),
            scope: SessionScope::new(),
        }))
    }

    async fn drop_unit(&self, unit_ref: &str) -> Result<()> {
        crate::sqlite::drop_unit_files(unit_ref).map_err(plugin_error_from_engine)
    }

    fn host_session(&self) -> Option<Box<dyn HostAdapterDatabaseSession>> {
        if let Some(conn) = &self.dedicated {
            return Some(Box::new(host_session_on(conn.clone())));
        }
        Some(Box::new(host_session()))
    }
}

struct SqliteSession {
    /// Dedicated connection for a binding session; `None` = shared library.
    dedicated: Option<DatabaseConnection>,
    /// File that holds this unit (see [`SqliteDatabase::unit_path`]).
    unit_path: Option<PathBuf>,
    /// The handles this session opened; dropping it rolls back and closes
    /// every one still open.
    scope: SessionScope,
}

impl SqliteSession {
    /// Where this session's snapshot and transaction handles run. SQLite
    /// has no connection lanes, so a binding's handles take the default
    /// (ungated) lanes.
    fn handle_connection<'a>(&'a self, lanes: &'a ConnectionLanes) -> HandleConnection<'a> {
        match &self.dedicated {
            Some(conn) => HandleConnection::Binding(conn, lanes),
            None => HandleConnection::Library,
        }
    }
}

/// A staged restore copy of one SQLite unit, in the guest's scratch
/// directory, swapped in with SQLite's online backup.
struct SqliteStagedUnit {
    /// Connection to the staging file.
    conn: DatabaseConnection,
    /// Staging file.
    staged: PathBuf,
    /// Live unit file the commit rewrites.
    live: PathBuf,
    /// Whether the unit is the host library (see [`StagedUnit::is_library`]).
    library: bool,
}

#[async_trait]
impl StagedUnit for SqliteStagedUnit {
    fn connection(&self) -> &DatabaseConnection {
        &self.conn
    }

    fn is_library(&self) -> bool {
        self.library
    }

    async fn assert_constraints(&self) -> Result<()> {
        crate::sqlite::assert_staged_constraints(&self.conn)
            .await
            .map_err(|err| PluginError::conflict(err.to_string()))
    }

    async fn commit(self: Box<Self>) -> Result<StagedUnitCommit> {
        let Self {
            conn, staged, live, ..
        } = *self;
        let _ = conn.close().await;
        let copy_from = staged.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            crate::sqlite::replace_with_staged(&copy_from, &live)
        })
        .await
        .map_err(|err| PluginError::internal(format!("restore swap task failed: {err}")))?;
        let cleanup = crate::sqlite::remove_staged_unit(&staged);
        outcome.map_err(plugin_error_from_engine)?;
        if let Err(err) = cleanup {
            tracing::warn!(error = %err, "could not remove the staged restore copy");
        }
        Ok(StagedUnitCommit::default())
    }

    async fn discard(self: Box<Self>) -> Result<()> {
        let Self { conn, staged, .. } = *self;
        let _ = conn.close().await;
        crate::sqlite::remove_staged_unit(&staged).map_err(plugin_error_from_engine)
    }
}

#[async_trait(?Send)]
impl AdapterDatabaseSession for SqliteSession {
    async fn capabilities(&self) -> Result<DbCapabilities> {
        self.scope.ensure_open()?;
        match &self.dedicated {
            Some(conn) => Ok(capabilities_for(conn)),
            None => guest_capabilities().await,
        }
    }

    async fn bootstrap(&self) -> Result<DbBootstrap> {
        self.scope.ensure_open()?;
        match &self.dedicated {
            Some(conn) => Ok(bootstrap_for(conn)),
            None => guest_bootstrap().await,
        }
    }

    async fn execute(&self, request: AdapterExecuteRequest) -> Result<ExecuteReply> {
        self.scope.ensure_open()?;
        match &self.dedicated {
            Some(conn) => guest_execute_request_on(conn, request).await,
            None => guest_execute_request(request).await,
        }
    }

    async fn execute_streamed(&self, request: AdapterExecuteRequest) -> Result<ExecuteStream> {
        self.scope.ensure_open()?;
        match &self.dedicated {
            Some(conn) => guest_execute_streamed_request_on(conn, request).await,
            None => guest_execute_streamed_request(request).await,
        }
    }

    async fn export_identity(&self) -> Result<Vec<DbIdentityHighWater>> {
        self.scope.ensure_open()?;
        match &self.dedicated {
            Some(conn) => guest_export_identity_on(conn)
                .await
                .map_err(plugin_error_from_engine),
            None => guest_export_identity()
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn import_identity(&self, rows: &[DbIdentityHighWater]) -> Result<()> {
        self.scope.ensure_open()?;
        match &self.dedicated {
            Some(conn) => guest_import_identity_on(conn, rows)
                .await
                .map_err(plugin_error_from_engine),
            None => guest_import_identity(rows)
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn list_user_relations(&self) -> Result<Vec<String>> {
        self.scope.ensure_open()?;
        match &self.dedicated {
            Some(conn) => guest_list_user_relations_on(conn)
                .await
                .map_err(plugin_error_from_engine),
            None => guest_list_user_relations()
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn prepare_unit_restore(&self) -> Result<()> {
        self.scope.ensure_open()?;
        match &self.dedicated {
            Some(conn) => guest_prepare_unit_restore_on(conn)
                .await
                .map_err(plugin_error_from_engine),
            None => guest_prepare_unit_restore()
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn drop_user_relations(&self, names: &[String]) -> Result<()> {
        self.scope.ensure_open()?;
        match &self.dedicated {
            Some(conn) => guest_drop_user_relations_on(conn, names)
                .await
                .map_err(plugin_error_from_engine),
            None => guest_drop_user_relations(names)
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn assert_restore_constraints(&self) -> Result<()> {
        self.scope.ensure_open()?;
        match &self.dedicated {
            Some(conn) => guest_assert_restore_constraints_on(conn)
                .await
                .map_err(plugin_error_from_engine),
            None => guest_assert_restore_constraints()
                .await
                .map_err(plugin_error_from_engine),
        }
    }

    async fn open_read_view(&self) -> Result<DbUnitHandle> {
        self.scope.ensure_open()?;
        bookclerk_db_guest::guest_open_read_view(&self.scope, self.dedicated.clone()).await
    }

    async fn open_staged_unit(&self) -> Result<DbUnitHandle> {
        self.scope.ensure_open()?;
        let live = self.unit_path.clone().ok_or_else(|| {
            PluginError::unsupported("this SQLite session has no database file to restore into")
        })?;
        let staged = crate::sqlite::staged_unit_path();
        let conn = crate::sqlite::open_staged_unit(&staged)
            .await
            .map_err(plugin_error_from_engine)?;
        let unit = SqliteStagedUnit {
            conn,
            staged,
            live,
            library: self.dedicated.is_none(),
        };
        bookclerk_db_guest::guest_register_staged_unit(&self.scope, Box::new(unit), true).await
    }

    async fn execute_on_handle(
        &self,
        handle: &str,
        request: AdapterExecuteRequest,
    ) -> Result<ExecuteReply> {
        bookclerk_db_guest::guest_execute_on_handle(&self.scope, handle, request).await
    }

    async fn export_handle_identity(&self, handle: &str) -> Result<Vec<DbIdentityHighWater>> {
        bookclerk_db_guest::guest_export_handle_identity(&self.scope, handle).await
    }

    async fn import_handle_identity(
        &self,
        handle: &str,
        rows: &[DbIdentityHighWater],
    ) -> Result<()> {
        bookclerk_db_guest::guest_import_handle_identity(&self.scope, handle, rows).await
    }

    async fn assert_handle_constraints(&self, handle: &str) -> Result<()> {
        bookclerk_db_guest::guest_assert_handle_constraints(&self.scope, handle).await
    }

    async fn commit_staged_unit(&self, handle: &str) -> Result<StagedUnitCommit> {
        bookclerk_db_guest::guest_commit_staged_unit(&self.scope, handle).await
    }

    async fn close_handle(&self, handle: &str) -> Result<()> {
        bookclerk_db_guest::guest_close_handle(&self.scope, handle).await
    }

    async fn open_snapshot(&self, options: SnapshotOptions) -> Result<DbUnitHandle> {
        let lanes = ConnectionLanes::default();
        guest_open_snapshot(&self.scope, self.handle_connection(&lanes), options).await
    }

    async fn begin_transaction(&self, options: TransactionOptions) -> Result<DbUnitHandle> {
        let lanes = ConnectionLanes::default();
        guest_begin_transaction(&self.scope, self.handle_connection(&lanes), options).await
    }

    async fn commit_transaction(&self, handle: &str) -> Result<()> {
        guest_commit_transaction(&self.scope, handle).await
    }

    async fn rollback_transaction(&self, handle: &str) -> Result<()> {
        guest_rollback_transaction(&self.scope, handle).await
    }

    async fn close(&self) -> Result<()> {
        // Ends every handle now; a caller that keeps the capability cannot
        // commit a pending write or open another handle afterwards.
        self.scope.close().await;
        Ok(())
    }
}

#[cfg(all(test, feature = "host-helpers"))]
mod tests {
    use super::*;
    use bookclerk_plugin_abi::{
        DbPlanStatementKind, DbResultSelection, DbValue, ExecuteRequest, ExecuteStreamLimits,
        TypedDbStatement,
    };

    /// Stamps a typed `SELECT` over constants, typed against the guest's own
    /// bookkeeping tables, so the guest accepts it as a proven request.
    fn stamped_select(operation_id: &str, sql: &str) -> AdapterExecuteRequest {
        let req = ExecuteRequest {
            operation_id: operation_id.into(),
            request_hash: String::new(),
            statements: vec![TypedDbStatement {
                sql: sql.into(),
                parameters: vec![],
                kind: DbPlanStatementKind::Select,
                max_rows: 0,
                result_selection: DbResultSelection::Rows,
                parameter_sets: Vec::new(),
            }],
            deadline_unix_ms: 0,
        };
        bookclerk_db_exec::stamp_adapter_execute(
            req,
            &bookclerk_plugin_abi::sql_host_bookkeeping_type_env(),
        )
        .expect("stamp proofs")
    }

    /// A dedicated (binding) session answers `executeStreamed` with the
    /// framed reply of the same batch `execute` would run.
    #[tokio::test]
    async fn dedicated_session_streams_the_reply() {
        let conn = crate::sqlite::open_memory_unchecked()
            .await
            .expect("memory db");
        let database = SqliteDatabase {
            dedicated: Some(conn),
            unit_path: None,
        };
        let session = database.open_session().await.expect("session");
        let caps = session.capabilities().await.expect("capabilities");
        assert!(caps.streams_results(), "first-party sqlite streams results");
        let reply = session
            .execute_streamed(stamped_select("stream-dedicated", "SELECT 7 AS n"))
            .await
            .expect("streamed reply")
            .collect(ExecuteStreamLimits::from_capabilities(&caps))
            .await
            .expect("frames decode");
        assert_eq!(reply.operation_id, "stream-dedicated");
        assert_eq!(reply.statements.len(), 1);
        assert_eq!(reply.statements[0].rows.len(), 1);
        assert_eq!(reply.statements[0].rows[0].values[0], DbValue::Int64(7));
    }

    /// A closed session refuses every further call, writes and opens
    /// included, while a session that stays open keeps working.
    #[tokio::test]
    async fn a_closed_session_refuses_further_calls() {
        use bookclerk_plugin_abi::PluginErrorCode;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("closed.db");
        let conn = crate::sqlite::open(&path).await.expect("open binding");
        let database = SqliteDatabase {
            dedicated: Some(conn),
            unit_path: Some(path),
        };
        let open = database.open_session().await.expect("session");
        let session = database.open_session().await.expect("session");
        session.close().await.expect("close");
        let refused = [
            session
                .execute(stamped_select("after-close", "SELECT 1 AS n"))
                .await
                .map(|_| ())
                .expect_err("execute"),
            session
                .execute_streamed(stamped_select("after-close", "SELECT 1 AS n"))
                .await
                .map(|_| ())
                .expect_err("execute_streamed"),
            session
                .open_read_view()
                .await
                .map(|_| ())
                .expect_err("view"),
            session
                .open_staged_unit()
                .await
                .map(|_| ())
                .expect_err("staged unit"),
        ];
        for err in refused {
            assert_eq!(err.code, PluginErrorCode::InvalidParams, "{err:?}");
        }
        open.execute(stamped_select("still-open", "SELECT 1 AS n"))
            .await
            .expect("an open session still executes");
    }

    /// A streamed read's rows count once against the row cap: the proxy
    /// charges each row as it reads it, and the stream does not charge it
    /// again, so a result of more than half the cap still fits.
    #[tokio::test]
    async fn streamed_rows_count_once_against_the_row_cap() {
        let conn = crate::sqlite::open_memory_unchecked()
            .await
            .expect("memory db");
        let database = SqliteDatabase {
            dedicated: Some(conn),
            unit_path: None,
        };
        let session = database.open_session().await.expect("session");
        let caps = session.capabilities().await.expect("capabilities");
        // Three fifths of the streamed row cap: past half, within the cap.
        let rows = caps.max_streamed_result_rows / 5 * 3;
        assert!(rows > 0, "sqlite advertises a streamed row cap");
        let sql = format!(
            "WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c WHERE n < {rows}) \
             SELECT n FROM c"
        );
        let reply = session
            .execute_streamed(stamped_select("stream-capped", &sql))
            .await
            .expect("streamed reply")
            .collect(ExecuteStreamLimits::from_capabilities(&caps))
            .await
            .expect("a result within the row cap streams");
        assert_eq!(
            reply.statements[0].rows.len(),
            usize::try_from(rows).expect("fits")
        );
    }

    /// A binding session opens a read view and a staged unit, and committing
    /// the staged unit replaces the live file's contents.
    #[tokio::test]
    async fn binding_session_reads_through_a_view_and_swaps_in_a_staged_unit() {
        use bookclerk_plugin_abi::PluginErrorCode;
        use sea_orm::ConnectionTrait;

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("binding.db");
        let conn = crate::sqlite::open(&path).await.expect("open binding");
        conn.execute_unprepared("CREATE TABLE old_only (id INTEGER PRIMARY KEY)")
            .await
            .expect("seed");
        let database = SqliteDatabase {
            dedicated: Some(conn.clone()),
            unit_path: Some(path.clone()),
        };
        let session = database.open_session().await.expect("session");

        let view = session.open_read_view().await.expect("read view");
        assert!(!view.replaces_in_place);
        let reply = session
            .execute_on_handle(&view.id, stamped_select("on-view", "SELECT 7 AS n"))
            .await
            .expect("select through the view");
        assert_eq!(reply.statements[0].rows[0].values[0], DbValue::Int64(7));
        session
            .export_handle_identity(&view.id)
            .await
            .expect("identity through the view");
        assert_eq!(
            session
                .assert_handle_constraints(&view.id)
                .await
                .expect_err("views are not checked")
                .code,
            PluginErrorCode::InvalidParams
        );
        session.close_handle(&view.id).await.expect("close view");
        assert_eq!(
            session
                .commit_staged_unit(&view.id)
                .await
                .expect_err("closed")
                .code,
            PluginErrorCode::NotFound
        );

        let discarded = session.open_staged_unit().await.expect("staged unit");
        session.close_handle(&discarded.id).await.expect("discard");

        let staged = session.open_staged_unit().await.expect("staged unit");
        assert!(staged.replaces_in_place);
        session
            .execute_on_handle(&staged.id, stamped_select("on-staged", "SELECT 1 AS n"))
            .await
            .expect("batch on the staged unit");
        session
            .import_handle_identity(&staged.id, &[])
            .await
            .expect("identity import");
        session
            .assert_handle_constraints(&staged.id)
            .await
            .expect("constraints hold");
        session
            .commit_staged_unit(&staged.id)
            .await
            .expect("swap in");
        let tables = conn
            .query_all_raw(sea_orm::Statement::from_string(
                sea_orm::DbBackend::Sqlite,
                "SELECT name FROM sqlite_master WHERE name = 'old_only'",
            ))
            .await
            .expect("schema");
        assert!(
            tables.is_empty(),
            "the empty staged unit replaced the live file"
        );

        let memory = SqliteDatabase {
            dedicated: Some(
                crate::sqlite::open_memory_unchecked()
                    .await
                    .expect("memory db"),
            ),
            unit_path: None,
        };
        assert_eq!(
            memory
                .open_session()
                .await
                .expect("session")
                .open_staged_unit()
                .await
                .expect_err("no file to restore into")
                .code,
            PluginErrorCode::Unsupported
        );
    }

    /// The shared library session streams through the process-wide
    /// connection, as the platform guest does for the host library.
    #[tokio::test]
    async fn shared_session_streams_through_the_process_connection() {
        let conn = crate::sqlite::open_memory_unchecked()
            .await
            .expect("memory db");
        set_connection(conn).await;
        let database = SqliteDatabase {
            dedicated: None,
            unit_path: None,
        };
        let session = database.open_session().await.expect("session");
        let caps = session.capabilities().await.expect("capabilities");
        let reply = session
            .execute_streamed(stamped_select("stream-shared", "SELECT 7 AS n"))
            .await
            .expect("streamed reply")
            .collect(ExecuteStreamLimits::from_capabilities(&caps))
            .await
            .expect("frames decode");
        assert_eq!(reply.operation_id, "stream-shared");
        assert_eq!(reply.statements[0].rows[0].values[0], DbValue::Int64(7));
    }
}
