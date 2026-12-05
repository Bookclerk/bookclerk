//! The `AdapterDatabaseSession` the D1 guest serves.
//!
//! It lives in the library, not the guest binary, so tests can run the
//! shared adapter conformance suite (`bookclerk-db-testkit`) against the
//! session the guest ships, on a mocked D1 HTTP API.

use async_trait::async_trait;
use bookclerk_plugin_abi::{
    AdapterExecuteRequest, DbIdentityHighWater, DbUnitHandle, IsolationReq, StagedUnitCommit,
};
use bookclerk_plugin_sdk::{
    AdapterDatabaseSession, DbBootstrap, DbCapabilities, ExecuteReply, ExecuteStream, PluginError,
};

/// D1 adapter session: typed atomic batches over the D1 HTTP API. D1 has no
/// interactive transactions, so `begin` answers `unsupported`; a backup reads
/// a local copy of a D1 export (see [`crate::export`]) and a restore writes a
/// new D1 database the host then rebinds to (see [`crate::units`]).
pub struct D1Session {
    /// Dedicated proxy of a binding open; `None` serves the shared library
    /// proxy installed at connect.
    dedicated: Option<crate::D1Proxy>,
    /// Database name of a binding open (bindings resolve by name); `None`
    /// for the library unit.
    binding_name: Option<String>,
}

impl D1Session {
    /// A session on `dedicated`, or on the shared library proxy when `None`.
    #[must_use]
    pub fn new(dedicated: Option<crate::D1Proxy>) -> Self {
        Self {
            dedicated,
            binding_name: None,
        }
    }

    /// A session on a binding's dedicated proxy and database name.
    #[must_use]
    pub fn for_binding(dedicated: crate::D1Proxy, binding_name: impl Into<String>) -> Self {
        Self {
            dedicated: Some(dedicated),
            binding_name: Some(binding_name.into()),
        }
    }

    /// The proxy this session runs on.
    fn proxy(&self) -> Result<crate::D1Proxy, PluginError> {
        if let Some(proxy) = &self.dedicated {
            return Ok(proxy.clone());
        }
        crate::shared_proxy().ok_or_else(|| PluginError::internal("d1 guest is not connected"))
    }
}

#[async_trait(?Send)]
impl AdapterDatabaseSession for D1Session {
    async fn capabilities(&self) -> Result<DbCapabilities, PluginError> {
        Ok(DbCapabilities::advertised_d1())
    }

    async fn bootstrap(&self) -> Result<DbBootstrap, PluginError> {
        Ok(DbBootstrap::sqlite())
    }

    async fn execute(&self, request: AdapterExecuteRequest) -> Result<ExecuteReply, PluginError> {
        request.require_proofs()?;
        if !matches!(request.isolation, IsolationReq::AtomicBatch) {
            return Err(PluginError::unsupported(
                "D1 supports AtomicBatch isolation only",
            ));
        }
        self.proxy()?
            .run_typed_atomic(&request.request, request.guest_receipt, &request.proofs)
            .await
            .map_err(crate::atomic::plugin_error_from_d1)
    }

    async fn execute_streamed(
        &self,
        request: AdapterExecuteRequest,
    ) -> Result<ExecuteStream, PluginError> {
        request.require_proofs()?;
        if !matches!(request.isolation, IsolationReq::AtomicBatch) {
            return Err(PluginError::unsupported(
                "D1 supports AtomicBatch isolation only",
            ));
        }
        let caps = DbCapabilities::advertised_d1().streamed().ok_or_else(|| {
            PluginError::unsupported("this adapter advertises no streamed result budget")
        })?;
        let reply = self
            .proxy()?
            .run_typed_atomic_with(
                &request.request,
                request.guest_receipt,
                &request.proofs,
                &caps,
            )
            .await
            .map_err(crate::atomic::plugin_error_from_d1)?;
        ExecuteStream::from_reply(&reply)
    }

    async fn export_identity(
        &self,
    ) -> Result<Vec<bookclerk_plugin_sdk::DbIdentityHighWater>, PluginError> {
        Err(PluginError::unsupported(
            "D1 does not advertise consistentBackupRead",
        ))
    }

    async fn import_identity(
        &self,
        _rows: &[bookclerk_plugin_sdk::DbIdentityHighWater],
    ) -> Result<(), PluginError> {
        Err(PluginError::unsupported(
            "D1 restores into a staged unit; use its handle",
        ))
    }

    async fn list_user_relations(&self) -> Result<Vec<String>, PluginError> {
        Err(PluginError::unsupported(
            "D1 does not advertise consistentBackupRead",
        ))
    }

    async fn prepare_unit_restore(&self) -> Result<(), PluginError> {
        Err(PluginError::unsupported(
            "D1 restores into a staged unit; use its handle",
        ))
    }

    async fn drop_user_relations(&self, _names: &[String]) -> Result<(), PluginError> {
        Err(PluginError::unsupported(
            "D1 restores into a staged unit; use its handle",
        ))
    }

    async fn assert_restore_constraints(&self) -> Result<(), PluginError> {
        Err(PluginError::unsupported(
            "D1 restores into a staged unit; constraints are asserted on its handle",
        ))
    }

    async fn open_read_view(&self) -> Result<DbUnitHandle, PluginError> {
        crate::export::open_read_view(&self.proxy()?).await
    }

    async fn open_staged_unit(&self) -> Result<DbUnitHandle, PluginError> {
        crate::units::open_staged_unit(&self.proxy()?, self.binding_name.as_deref()).await
    }

    async fn execute_on_handle(
        &self,
        handle: &str,
        request: AdapterExecuteRequest,
    ) -> Result<ExecuteReply, PluginError> {
        if crate::export::is_read_view(handle).await {
            return bookclerk_db_guest::guest_execute_on_handle(handle, request).await;
        }
        crate::units::execute_on_staged(handle, request)
            .await
            .unwrap_or_else(|| Err(unknown_handle(handle)))
    }

    async fn export_handle_identity(
        &self,
        handle: &str,
    ) -> Result<Vec<DbIdentityHighWater>, PluginError> {
        if crate::export::is_read_view(handle).await {
            return bookclerk_db_guest::guest_export_handle_identity(handle).await;
        }
        crate::units::export_staged_identity(handle)
            .await
            .unwrap_or_else(|| Err(unknown_handle(handle)))
    }

    async fn import_handle_identity(
        &self,
        handle: &str,
        rows: &[DbIdentityHighWater],
    ) -> Result<(), PluginError> {
        if crate::export::is_read_view(handle).await {
            return bookclerk_db_guest::guest_import_handle_identity(handle, rows).await;
        }
        crate::units::import_staged_identity(handle, rows)
            .await
            .unwrap_or_else(|| Err(unknown_handle(handle)))
    }

    async fn assert_handle_constraints(&self, handle: &str) -> Result<(), PluginError> {
        if crate::export::is_read_view(handle).await {
            return bookclerk_db_guest::guest_assert_handle_constraints(handle).await;
        }
        crate::units::assert_staged_constraints(handle)
            .await
            .unwrap_or_else(|| Err(unknown_handle(handle)))
    }

    async fn commit_staged_unit(&self, handle: &str) -> Result<StagedUnitCommit, PluginError> {
        if crate::export::is_read_view(handle).await {
            return bookclerk_db_guest::guest_commit_staged_unit(handle).await;
        }
        crate::units::commit_staged(handle)
            .await
            .unwrap_or_else(|| Err(unknown_handle(handle)))
    }

    async fn close_handle(&self, handle: &str) -> Result<(), PluginError> {
        if let Some(closed) = crate::export::close_read_view(handle).await {
            return closed;
        }
        crate::units::close_staged(handle).await.unwrap_or(Ok(()))
    }
}

/// `not_found` for a handle this guest does not hold.
fn unknown_handle(handle: &str) -> PluginError {
    PluginError::not_found(format!("unknown database unit handle `{handle}`"))
}
