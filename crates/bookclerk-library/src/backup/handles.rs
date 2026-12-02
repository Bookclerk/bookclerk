//! Adapter-held read views and staged units, as backup and restore use them.
//!
//! Capture never opens a host transaction: it asks the adapter for a
//! consistent read view and reads every table through it. Restore never
//! rewrites the live unit in place: it writes a fresh staging unit the
//! adapter created, checks it, and asks the adapter to swap it in atomically.
//! The adapter decides how (a read transaction, an exported copy, a staged
//! file or schema); see `docs/adr/sql-database-contract.md`.

use std::sync::Arc;

use bookclerk_plugin_abi::{SharedAdapterBackupOps, StagedUnitCommit};
use sea_orm::DatabaseConnection;

use crate::error::Result;

/// Opens adapter-held unit handles for one logical database unit.
#[async_trait::async_trait]
pub trait AdapterUnitHandles: Send + Sync {
    /// Opens a consistent, read-only view of the unit.
    ///
    /// # Errors
    ///
    /// Returns when the adapter cannot provide one (`unsupported` without
    /// `consistentBackupRead`) or the call fails.
    async fn open_read_view(&self) -> Result<UnitHandle>;

    /// Opens a fresh, empty staging unit beside the live one.
    ///
    /// # Errors
    ///
    /// Returns when the adapter cannot provide one (`unsupported` without
    /// `atomicUnitRestore`) or the call fails.
    async fn open_staged_unit(&self) -> Result<UnitHandle>;
}

/// Shared handle stored on backup and restore options.
pub type SharedAdapterUnitHandles = Arc<dyn AdapterUnitHandles>;

/// Commits or releases one open handle.
#[async_trait::async_trait]
pub trait UnitHandleControl: Send + Sync {
    /// Atomically makes a staged unit the live unit and closes the handle.
    ///
    /// # Errors
    ///
    /// Returns when the swap fails; the live unit is then unchanged.
    async fn commit(&self) -> Result<StagedUnitCommit>;

    /// Releases a read view or discards an uncommitted staged unit.
    ///
    /// # Errors
    ///
    /// Returns when the adapter cannot release the handle.
    async fn close(&self) -> Result<()>;
}

/// One open read view or staged unit.
pub struct UnitHandle {
    /// Connection whose every statement runs on the handle.
    pub conn: DatabaseConnection,
    /// Identity and constraint primitives bound to the handle.
    pub ops: SharedAdapterBackupOps,
    /// Commit (staged units) and release.
    pub control: Arc<dyn UnitHandleControl>,
    /// Staged units: whether committing replaces the live unit under its
    /// existing identity (otherwise the commit names a new unit to rebind).
    pub replaces_in_place: bool,
}

impl std::fmt::Debug for UnitHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UnitHandle")
            .field("replaces_in_place", &self.replaces_in_place)
            .finish_non_exhaustive()
    }
}
