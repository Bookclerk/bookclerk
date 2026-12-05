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

    /// Whether [`AdapterUnitHandles::rebind`] can point the live binding at a
    /// new unit. A staged unit that does not replace the live one in place is
    /// refused before anything is written when this is false.
    fn can_rebind(&self) -> bool {
        false
    }

    /// Points the live binding at `unit_ref`, the new unit a staged commit
    /// created, then drops the unit it replaced. Afterwards either the
    /// binding names the new unit or it still names the old one, which is
    /// then untouched.
    ///
    /// # Errors
    ///
    /// Returns when the binding cannot be repointed; the old unit is then
    /// still live and the new one is dropped when possible.
    async fn rebind(&self, unit_ref: &str) -> Result<()> {
        Err(crate::error::LibraryError::Schema(format!(
            "this host cannot rebind a database unit (new unit `{unit_ref}` was left behind)"
        )))
    }
}

/// Shared handle stored on backup and restore options.
pub type SharedAdapterUnitHandles = Arc<dyn AdapterUnitHandles>;

/// Repoints one logical database at a new adapter unit after a staged
/// restore committed into it (`replacesInPlace = false`), for example a new
/// D1 database. The host implements it: config for the library unit, the
/// plugin database registry for a binding.
#[async_trait::async_trait]
pub trait UnitRebind: Send + Sync {
    /// Points the binding at `unit_ref` and drops the unit it replaced.
    ///
    /// # Errors
    ///
    /// Returns when the binding cannot be repointed; the old unit is then
    /// still live.
    async fn rebind(&self, unit_ref: &str) -> Result<()>;
}

/// Shared rebind stored on unit handles.
pub type SharedUnitRebind = Arc<dyn UnitRebind>;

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
