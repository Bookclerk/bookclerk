//! The executor a host attaches to run one typed atomic batch on a guest.
//!
//! The library's `atomic_txn` re-exports it beside the named-operation
//! backend; it lives here so test executors over a bare connection need
//! only the schema crate.

use async_trait::async_trait;

/// Runs a host-authorized typed [`bookclerk_plugin_abi::ExecuteRequest`] as one guest `executeAtomic`.
///
/// First-party hosts attach this alongside the library's `AtomicTxnBackend` so granted job
/// sessions do not round-trip through the SeaORM proxy (`BEGIN` + nested
/// `query`/`execute`). In-process tests leave it unset and run the same
/// request on the local connection.
#[async_trait]
pub trait TypedAtomicExec: Send + Sync {
    /// Executes `req` as one typed atomic batch.
    ///
    /// # Errors
    ///
    /// Returns a plugin ABI error when validation, transport, or the engine
    /// rejects the batch.
    async fn execute_typed(
        &self,
        envelope: bookclerk_db_exec::AdapterExecuteRequest,
    ) -> std::result::Result<bookclerk_plugin_abi::ExecuteReply, bookclerk_plugin_abi::PluginError>;
}
