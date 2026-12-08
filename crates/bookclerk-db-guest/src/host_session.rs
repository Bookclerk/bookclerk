//! Host-private adapter session helpers (first-party database guests only):
//! the envelope `execute` that persists guest receipts.
//!
//! Interactive transactions are the public `AdapterDatabaseSession` handle
//! methods (see [`crate::guest_begin_transaction`]).

use bookclerk_plugin_abi::{AdapterExecuteRequest, HostAdapterDatabaseSession};
use bookclerk_plugin_abi::{ExecuteReply, Result};
use sea_orm::DatabaseConnection;

use crate::session::{guest_execute_atomic, guest_execute_atomic_on, ConnectionLanes};
use bookclerk_plugin_sdk::database_adapter::plugin_error_from_engine;

/// Host-private envelope session on the shared library connection.
pub struct GuestHostAdapterSession;

#[async_trait::async_trait(?Send)]
impl HostAdapterDatabaseSession for GuestHostAdapterSession {
    async fn execute(&self, request: AdapterExecuteRequest) -> Result<ExecuteReply> {
        guest_execute_atomic(request)
            .await
            .map_err(plugin_error_from_engine)
    }
}

/// Returns the default host adapter session on the shared guest connection.
pub fn host_session() -> GuestHostAdapterSession {
    GuestHostAdapterSession
}

/// Host-private envelope session bound to one dedicated connection (named bindings).
pub struct BoundGuestHostAdapterSession {
    /// The binding's dedicated connection.
    conn: DatabaseConnection,
    /// Lanes of `conn`, shared with the adapter's own sessions on it.
    lanes: ConnectionLanes,
}

#[async_trait::async_trait(?Send)]
impl HostAdapterDatabaseSession for BoundGuestHostAdapterSession {
    async fn execute(&self, request: AdapterExecuteRequest) -> Result<ExecuteReply> {
        let _lane = self.lanes.enter(request.request.deadline_unix_ms).await?;
        guest_execute_atomic_on(&self.conn, request).await
    }
}

/// Host envelope session that persists guest receipts on `conn`.
#[must_use]
pub fn host_session_on(conn: DatabaseConnection) -> BoundGuestHostAdapterSession {
    let lanes = ConnectionLanes::for_connection(&conn);
    host_session_in_lanes(conn, lanes)
}

/// [`host_session_on`] whose batches take `lanes`, the lanes the adapter's
/// own sessions on `conn` share, so the binding's batches from both paths
/// stay within its pool.
#[must_use]
pub fn host_session_in_lanes(
    conn: DatabaseConnection,
    lanes: ConnectionLanes,
) -> BoundGuestHostAdapterSession {
    BoundGuestHostAdapterSession { conn, lanes }
}
