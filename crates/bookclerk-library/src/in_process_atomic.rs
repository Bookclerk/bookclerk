//! Named atomic operations on the local SQLite connection (no plugin RPC).
//!
//! A store opened by a local tool, or by a test that does not go through
//! the test kit, has no database plugin to send named operations to. This
//! runner applies the same compiled plans on its own connection, as one
//! native transaction each, and holds them to the shipped SQLite adapter's
//! advertisement so a plan the adapter would refuse fails here too, and a
//! reply over its result budgets rolls back with the typed limit.

use async_trait::async_trait;
use bookclerk_plugin_abi::DbCapabilities;
use sea_orm::DatabaseConnection;

use crate::atomic_ops::DbAtomicResult;
use crate::error::Result;
use crate::named_atomic::{NamedAtomicBackend, NamedAtomicRunner};
use crate::sql_plan::{validate_plan, CompiledAtomic};

/// Runs compiled named plans on a local SeaORM SQLite connection.
#[derive(Debug, Clone)]
pub struct InProcessSqlite {
    /// Open library connection (already migrated).
    db: DatabaseConnection,
}

#[async_trait]
impl NamedAtomicRunner for InProcessSqlite {
    async fn run_compiled(
        &self,
        compiled: CompiledAtomic,
        _operation_id: String,
    ) -> Result<DbAtomicResult> {
        let caps = DbCapabilities::advertised_sqlite();
        validate_plan(&compiled, &caps)?;
        // The adapter's result budgets too (#822): a reply it would refuse
        // rolls back here instead of committing.
        crate::sql_plan::execute_compiled_on_with_caps(&self.db, compiled, &caps).await
    }
}

/// The [`crate::AtomicTxnBackend`] over a local SQLite connection.
pub type InProcessSqliteAtomic = NamedAtomicBackend<InProcessSqlite>;

impl InProcessSqliteAtomic {
    /// The backend over `db`, an open and migrated library connection.
    #[must_use]
    pub fn on(db: DatabaseConnection) -> Self {
        Self::new(InProcessSqlite { db })
    }
}
