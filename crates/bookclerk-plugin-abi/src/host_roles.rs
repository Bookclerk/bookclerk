//! Host-private ABI roles (not exposed to third-party plugin authors).
//!
//! Interactive transactions are public [`crate::AdapterDatabaseSession`]
//! handle methods (`beginTransaction`, `commitTransaction`,
//! `rollbackTransaction`); only the envelope execute stays host-private.

use crate::Result;

/// Host-only view of an open adapter session.
#[async_trait::async_trait(?Send)]
pub trait HostAdapterDatabaseSession {
    /// Typed atomic execute on this host-private session.
    async fn execute(
        &self,
        request: crate::host_envelope::AdapterExecuteRequest,
    ) -> Result<crate::ExecuteReply> {
        let _ = request;
        Err(crate::PluginError::unsupported(
            "host execute not implemented",
        ))
    }
}
