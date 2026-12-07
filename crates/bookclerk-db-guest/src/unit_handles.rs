//! Adapter-held read views and staged restore units (`AdapterDatabaseSession`
//! unit-handle methods) for the first-party SeaORM guests.
//!
//! The host never holds a transaction across calls: it holds an opaque handle
//! id, and this guest keeps the state behind it.
//!
//! - A **read view** is a `ConsistentSnapshot` transaction owned by a guest
//!   transaction worker (SQLite read transaction, PostgreSQL
//!   `REPEATABLE READ READ ONLY`). Only `SELECT` statements run on it.
//! - A **staged unit** is a fresh, empty database the adapter created beside
//!   the live one ([`StagedUnit`]). Each batch on it commits on its own; the
//!   live unit changes only when the adapter's [`StagedUnit::commit`] swaps
//!   it in atomically.

use std::collections::HashMap;
use std::sync::LazyLock;

use bookclerk_plugin_abi::{
    AdapterExecuteRequest, DbIdentityHighWater, DbPlanStatementKind, DbUnitHandle, ExecuteReply,
    IsolationReq, PluginError, StagedUnitCommit,
};
use bookclerk_plugin_sdk::database_adapter::plugin_error_from_engine;
use sea_orm::DatabaseConnection;
use tokio::sync::Mutex;

use crate::session::{
    guest_begin_library_read_view, guest_begin_on_isolated, guest_execute_atomic_on_txn_envelope,
    guest_export_identity_on, guest_export_identity_on_txn, guest_import_identity_on,
    guest_rollback, ConnectionLanes, LanePermit,
};

/// Result of a unit-handle call, with a typed plugin error.
type Result<T> = std::result::Result<T, PluginError>;

/// A fresh database an adapter created for a restore, beside the live unit.
#[async_trait::async_trait]
pub trait StagedUnit: Send + Sync {
    /// Connection to the staged database. Batches on it commit on their own.
    fn connection(&self) -> &DatabaseConnection;

    /// True when this is the host library unit (statements type against the
    /// host bookkeeping schema), false for a plugin database binding.
    fn is_library(&self) -> bool;

    /// Fails unless every constraint of the staged database holds.
    ///
    /// # Errors
    ///
    /// `conflict` naming a violated constraint, or the engine's error.
    async fn assert_constraints(&self) -> Result<()>;

    /// Atomically makes the staged database the live unit, then releases the
    /// staged resources. Afterwards either the whole staged database is live
    /// or the old unit still is.
    ///
    /// # Errors
    ///
    /// Fails when the swap cannot be made; the live unit is then unchanged.
    async fn commit(self: Box<Self>) -> Result<StagedUnitCommit>;

    /// Drops the staged database without touching the live unit.
    ///
    /// # Errors
    ///
    /// Fails when the staged resources cannot be released.
    async fn discard(self: Box<Self>) -> Result<()>;
}

/// What one open handle id stands for.
enum HandleState {
    /// A consistent read transaction owned by a guest transaction worker.
    ReadView {
        /// Guest transaction id of the snapshot.
        txn_id: String,
        /// Lane of a binding's connection the view holds while open (the
        /// library view holds its lane in its transaction worker).
        _lane: Option<LanePermit>,
    },
    /// A staged restore unit and its adapter-owned swap.
    Staged(Box<dyn StagedUnit>),
}

/// Open handles of this guest process by id.
static HANDLES: LazyLock<Mutex<HashMap<String, HandleState>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// What a call on a handle needs, copied out so no lock is held across
/// engine work.
enum HandleTarget {
    /// Read view: its snapshot transaction id.
    ReadView(String),
    /// Staged unit: its connection and whether it is the library unit.
    Staged(DatabaseConnection, bool),
}

/// Looks up `id`.
///
/// # Errors
///
/// `not_found` when the handle is unknown or already closed.
async fn target(id: &str) -> Result<HandleTarget> {
    let handles = HANDLES.lock().await;
    match handles.get(id) {
        Some(HandleState::ReadView { txn_id, .. }) => Ok(HandleTarget::ReadView(txn_id.clone())),
        Some(HandleState::Staged(unit)) => Ok(HandleTarget::Staged(
            unit.connection().clone(),
            unit.is_library(),
        )),
        None => Err(PluginError::not_found(format!(
            "unknown database unit handle `{id}`"
        ))),
    }
}

/// Registers `state` under a fresh id.
async fn register(state: HandleState, replaces_in_place: bool) -> DbUnitHandle {
    let id = uuid::Uuid::new_v4().to_string();
    HANDLES.lock().await.insert(id.clone(), state);
    DbUnitHandle {
        id,
        replaces_in_place,
    }
}

/// Opens a consistent, read-only view: the shared library connection when
/// `conn` is `None`, otherwise the given binding connection.
///
/// # Errors
///
/// `unavailable` when the library runs in lanes (PostgreSQL) and none is
/// free (a view never waits for one), and the engine's error when the
/// snapshot transaction cannot begin.
pub async fn guest_open_read_view(conn: Option<DatabaseConnection>) -> Result<DbUnitHandle> {
    let txn_id = match conn {
        None => guest_begin_library_read_view().await?,
        Some(conn) => guest_begin_on_isolated(conn, IsolationReq::ConsistentSnapshot)
            .await
            .map_err(plugin_error_from_engine)?,
    };
    Ok(register(
        HandleState::ReadView {
            txn_id,
            _lane: None,
        },
        false,
    )
    .await)
}

/// [`guest_open_read_view`] on a binding's dedicated connection, holding
/// one of `lanes` while the view is open so the binding's batches and its
/// views never need more connections than its pool has.
///
/// # Errors
///
/// `unavailable` when every lane is taken (the view never waits: the host
/// opens views on its session loop, where a wait only a later close could
/// end would stall the session), and what [`guest_open_read_view`] returns
/// otherwise.
pub async fn guest_open_read_view_in_lanes(
    conn: DatabaseConnection,
    lanes: &ConnectionLanes,
) -> Result<DbUnitHandle> {
    let lane = lanes.try_enter()?;
    let txn_id = guest_begin_on_isolated(conn, IsolationReq::ConsistentSnapshot)
        .await
        .map_err(plugin_error_from_engine)?;
    Ok(register(
        HandleState::ReadView {
            txn_id,
            _lane: Some(lane),
        },
        false,
    )
    .await)
}

/// Registers a staged unit the adapter just created.
pub async fn guest_register_staged_unit(
    unit: Box<dyn StagedUnit>,
    replaces_in_place: bool,
) -> DbUnitHandle {
    register(HandleState::Staged(unit), replaces_in_place).await
}

/// Runs one atomic batch on a handle.
///
/// # Errors
///
/// `not_found` for an unknown handle, `invalid_params` for a statement that
/// is not a `SELECT` on a read view, and the engine's error otherwise.
pub async fn guest_execute_on_handle(
    id: &str,
    mut request: AdapterExecuteRequest,
) -> Result<ExecuteReply> {
    match target(id).await? {
        HandleTarget::ReadView(txn_id) => {
            if let Some(stmt) = request
                .request
                .statements
                .iter()
                .find(|stmt| stmt.kind != DbPlanStatementKind::Select)
            {
                return Err(PluginError::invalid_params(format!(
                    "a read view runs SELECT statements only (got {:?})",
                    stmt.kind
                )));
            }
            request.isolation = IsolationReq::NestedSavepoint;
            guest_execute_atomic_on_txn_envelope(txn_id, request).await
        }
        HandleTarget::Staged(conn, is_library) => {
            request.isolation = IsolationReq::AtomicBatch;
            if is_library {
                crate::session::guest_execute_atomic_on_library(&conn, request).await
            } else {
                crate::session::guest_execute_atomic_on(&conn, request).await
            }
        }
    }
}

/// Identity high-water marks as the handle sees them.
///
/// # Errors
///
/// `not_found` for an unknown handle, or the engine's error.
pub async fn guest_export_handle_identity(id: &str) -> Result<Vec<DbIdentityHighWater>> {
    match target(id).await? {
        HandleTarget::ReadView(txn_id) => guest_export_identity_on_txn(txn_id).await,
        HandleTarget::Staged(conn, _) => guest_export_identity_on(&conn).await,
    }
    .map_err(plugin_error_from_engine)
}

/// Applies identity high-water marks to a staged unit.
///
/// # Errors
///
/// `not_found` for an unknown handle, `invalid_params` for a read view, or
/// the engine's error.
pub async fn guest_import_handle_identity(id: &str, rows: &[DbIdentityHighWater]) -> Result<()> {
    match target(id).await? {
        HandleTarget::ReadView(_) => Err(PluginError::invalid_params(
            "identity cannot be imported into a read view",
        )),
        HandleTarget::Staged(conn, _) => guest_import_identity_on(&conn, rows)
            .await
            .map_err(plugin_error_from_engine),
    }
}

/// Fails unless every constraint of the staged unit holds.
///
/// # Errors
///
/// `not_found` for an unknown handle, `invalid_params` for a read view, or
/// the adapter's constraint failure.
pub async fn guest_assert_handle_constraints(id: &str) -> Result<()> {
    let handles = HANDLES.lock().await;
    match handles.get(id) {
        Some(HandleState::Staged(unit)) => unit.assert_constraints().await,
        Some(HandleState::ReadView { .. }) => Err(PluginError::invalid_params(
            "constraints are asserted on a staged unit, not a read view",
        )),
        None => Err(PluginError::not_found(format!(
            "unknown database unit handle `{id}`"
        ))),
    }
}

/// Swaps a staged unit in and closes its handle.
///
/// # Errors
///
/// `not_found` for an unknown handle, `invalid_params` for a read view (which
/// stays open), or the adapter's swap failure.
pub async fn guest_commit_staged_unit(id: &str) -> Result<StagedUnitCommit> {
    let state = {
        let mut handles = HANDLES.lock().await;
        match handles.remove(id) {
            Some(HandleState::Staged(unit)) => unit,
            Some(view @ HandleState::ReadView { .. }) => {
                handles.insert(id.to_string(), view);
                return Err(PluginError::invalid_params(
                    "a read view cannot be committed",
                ));
            }
            None => {
                return Err(PluginError::not_found(format!(
                    "unknown database unit handle `{id}`"
                )))
            }
        }
    };
    state.commit().await
}

/// Releases a read view, or discards an uncommitted staged unit. Unknown ids
/// are success.
///
/// # Errors
///
/// Fails when the snapshot cannot be rolled back or the staged unit cannot
/// be dropped.
pub async fn guest_close_handle(id: &str) -> Result<()> {
    let state = HANDLES.lock().await.remove(id);
    match state {
        None => Ok(()),
        Some(HandleState::ReadView { txn_id, .. }) => guest_rollback(txn_id)
            .await
            .map_err(plugin_error_from_engine),
        Some(HandleState::Staged(unit)) => unit.discard().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bookclerk_plugin_abi::{
        DbResultSelection, ExecuteRequest, PluginErrorCode, TypedDbStatement,
    };
    use std::sync::{Arc, Mutex as StdMutex};

    /// Staged unit over an in-memory database that records the swap calls.
    struct MemoryUnit {
        /// The staged database.
        conn: DatabaseConnection,
        /// Whether statements type against the host library schema.
        library: bool,
        /// Calls made on the unit, in order.
        log: Arc<StdMutex<Vec<&'static str>>>,
    }

    #[async_trait::async_trait]
    impl StagedUnit for MemoryUnit {
        fn connection(&self) -> &DatabaseConnection {
            &self.conn
        }

        fn is_library(&self) -> bool {
            self.library
        }

        async fn assert_constraints(&self) -> Result<()> {
            self.log.lock().expect("log").push("assert");
            Ok(())
        }

        async fn commit(self: Box<Self>) -> Result<StagedUnitCommit> {
            self.log.lock().expect("log").push("commit");
            Ok(StagedUnitCommit::default())
        }

        async fn discard(self: Box<Self>) -> Result<()> {
            self.log.lock().expect("log").push("discard");
            Ok(())
        }
    }

    /// A stamped one-statement request against the host schema.
    fn request(op: &str, sql: &str, kind: DbPlanStatementKind) -> AdapterExecuteRequest {
        let req = ExecuteRequest {
            operation_id: op.into(),
            request_hash: String::new(),
            statements: vec![TypedDbStatement {
                sql: sql.into(),
                parameters: vec![],
                kind,
                max_rows: 8,
                result_selection: if kind == DbPlanStatementKind::Select {
                    DbResultSelection::Rows
                } else {
                    DbResultSelection::AffectedRows
                },
            }],
            deadline_unix_ms: 0,
        };
        bookclerk_db_exec::stamp_adapter_execute(
            req,
            &bookclerk_library::migrations::host_sql_type_env(),
        )
        .expect("stamp host proofs")
    }

    /// An in-memory database with the host schema.
    async fn memory() -> DatabaseConnection {
        bookclerk_plugin_database_sqlite::open_memory()
            .await
            .expect("memory database")
    }

    #[tokio::test]
    async fn unknown_handles_are_not_found_and_close_is_idempotent() {
        let id = "no-such-handle";
        let codes = [
            guest_execute_on_handle(
                id,
                request("unknown", "SELECT 1 AS n", DbPlanStatementKind::Select),
            )
            .await
            .map(|_| ())
            .expect_err("execute"),
            guest_export_handle_identity(id)
                .await
                .map(|_| ())
                .expect_err("export"),
            guest_import_handle_identity(id, &[])
                .await
                .expect_err("import"),
            guest_assert_handle_constraints(id)
                .await
                .expect_err("assert"),
            guest_commit_staged_unit(id)
                .await
                .map(|_| ())
                .expect_err("commit"),
        ]
        .map(|err| err.code);
        assert!(codes.iter().all(|code| *code == PluginErrorCode::NotFound));
        guest_close_handle(id).await.expect("unknown ids close");
    }

    #[tokio::test]
    async fn a_read_view_reads_and_refuses_every_write() {
        let view = guest_open_read_view(Some(memory().await))
            .await
            .expect("open view");
        assert!(!view.replaces_in_place);
        let reply = guest_execute_on_handle(
            &view.id,
            request("view-read", "SELECT 7 AS n", DbPlanStatementKind::Select),
        )
        .await
        .expect("select on a view");
        assert_eq!(reply.statements.len(), 1);
        let write = guest_execute_on_handle(
            &view.id,
            request(
                "view-write",
                "DELETE FROM bookclerk_slots",
                DbPlanStatementKind::Execute,
            ),
        )
        .await
        .expect_err("writes are refused");
        assert_eq!(write.code, PluginErrorCode::InvalidParams);
        guest_export_handle_identity(&view.id)
            .await
            .expect("identity through the view");
        for err in [
            guest_import_handle_identity(&view.id, &[])
                .await
                .expect_err("import"),
            guest_assert_handle_constraints(&view.id)
                .await
                .expect_err("assert"),
            guest_commit_staged_unit(&view.id)
                .await
                .map(|_| ())
                .expect_err("commit"),
        ] {
            assert_eq!(err.code, PluginErrorCode::InvalidParams);
        }
        guest_close_handle(&view.id).await.expect("close view");
        assert_eq!(
            guest_export_handle_identity(&view.id)
                .await
                .expect_err("closed")
                .code,
            PluginErrorCode::NotFound
        );
    }

    #[tokio::test]
    async fn a_binding_view_in_lanes_and_its_host_session_run_on_the_binding() {
        use bookclerk_plugin_abi::HostAdapterDatabaseSession;
        let conn = memory().await;
        let lanes = ConnectionLanes::for_connection(&conn);
        let view = guest_open_read_view_in_lanes(conn.clone(), &lanes)
            .await
            .expect("open view in lanes");
        let reply = guest_execute_on_handle(
            &view.id,
            request("lanes-read", "SELECT 3 AS n", DbPlanStatementKind::Select),
        )
        .await
        .expect("select on the view");
        assert_eq!(reply.statements.len(), 1);
        guest_close_handle(&view.id).await.expect("close view");

        let host = crate::host_session_on(conn);
        let reply = host
            .execute(request(
                "lanes-host-write",
                "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('lanes', 1)",
                DbPlanStatementKind::Execute,
            ))
            .await
            .expect("envelope batch on the binding");
        assert_eq!(reply.statements.len(), 1);
    }

    #[tokio::test]
    async fn a_library_staged_unit_runs_batches_then_commits_or_discards() {
        let log = Arc::new(StdMutex::new(Vec::new()));
        let unit = MemoryUnit {
            conn: memory().await,
            library: true,
            log: Arc::clone(&log),
        };
        let handle = guest_register_staged_unit(Box::new(unit), true).await;
        assert!(handle.replaces_in_place);
        guest_execute_on_handle(
            &handle.id,
            request(
                "staged-write",
                "INSERT INTO bookclerk_slots (slot_key, bump) VALUES ('staged', 1)",
                DbPlanStatementKind::Execute,
            ),
        )
        .await
        .expect("write on the staged unit");
        let marks = guest_export_handle_identity(&handle.id)
            .await
            .expect("export");
        guest_import_handle_identity(&handle.id, &marks)
            .await
            .expect("import");
        guest_assert_handle_constraints(&handle.id)
            .await
            .expect("assert");
        let commit = guest_commit_staged_unit(&handle.id).await.expect("commit");
        assert!(commit.unit_ref.is_empty());
        assert_eq!(*log.lock().expect("log"), ["assert", "commit"]);

        let discarded = guest_register_staged_unit(
            Box::new(MemoryUnit {
                conn: memory().await,
                library: false,
                log: Arc::clone(&log),
            }),
            true,
        )
        .await;
        guest_close_handle(&discarded.id).await.expect("discard");
        assert_eq!(*log.lock().expect("log"), ["assert", "commit", "discard"]);
    }
}
