//! Host-private Cap'n Proto RPC adapters (the envelope execute).
//!
//! Interactive transactions are public `AdapterDatabaseSession` handle
//! methods; see [`crate::AdapterDatabaseSession::begin_transaction`].

use capnp::capability::FromClientHook;

use crate::host_roles::HostAdapterDatabaseSession;
use crate::plugin_capnp::adapter_database_session as adapter_database_session_capnp;
use crate::plugin_host_capnp::host_adapter_database_session as host_adapter_database_session_capnp;
use crate::rpc::from_capnp;
use crate::Result;

/// Host-side client for the host-private envelope `execute` on an open
/// adapter session capability.
pub struct HostAdapterDatabaseSessionClient {
    /// The session capability cast to the host-private interface.
    client: host_adapter_database_session_capnp::Client,
}

impl HostAdapterDatabaseSessionClient {
    /// Casts a public adapter session capability to the host-private interface.
    pub fn from_session_client(client: adapter_database_session_capnp::Client) -> Self {
        Self {
            client: client
                .client
                .cast_to::<host_adapter_database_session_capnp::Client>(),
        }
    }
}

#[async_trait::async_trait(?Send)]
impl HostAdapterDatabaseSession for HostAdapterDatabaseSessionClient {
    async fn execute(
        &self,
        request: crate::host_envelope::AdapterExecuteRequest,
    ) -> Result<crate::ExecuteReply> {
        let mut req = self.client.execute_request();
        crate::db_rpc::write_adapter_execute_request(req.get().init_request(), &request)?;
        let reply = req.send().promise.await.map_err(from_capnp)?;
        crate::db_rpc::read_execute_result_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }
}
