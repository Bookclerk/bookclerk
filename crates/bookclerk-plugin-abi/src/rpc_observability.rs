//! Cap'n Proto glue for the `observabilityDestination` entrypoint a plugin
//! serves and the host calls.
//!
//! The host checks what the plugin returns
//! ([`crate::observability::outcome_after_reply`]) after the call, so this
//! glue only moves the batch and the reply.

use std::rc::Rc;
use std::sync::Arc;

use super::from_capnp;
use crate::generated::{
    read_observability_batch, read_observability_reply, write_observability_batch,
    write_observability_reply, ObservabilityBatch, ObservabilityOutcome,
};
use crate::plugin_capnp::observability_destination as destination_capnp;
use crate::roles::ObservabilityDestination;
use crate::rpc_types::HealthOk;
use crate::Result;

/// Guest-side server for the `observabilityDestination` entrypoint.
pub(super) struct ObservabilityDestinationServer {
    /// Guest implementation.
    pub(super) inner: Arc<dyn ObservabilityDestination>,
}

impl destination_capnp::Server for ObservabilityDestinationServer {
    async fn health(
        self: Rc<Self>,
        _params: destination_capnp::HealthParams,
        mut results: destination_capnp::HealthResults,
    ) -> capnp::Result<()> {
        let outcome = self.inner.health().await;
        super::write_health_reply(results.get().init_result(), outcome);
        Ok(())
    }

    async fn logs(
        self: Rc<Self>,
        params: destination_capnp::LogsParams,
        mut results: destination_capnp::LogsResults,
    ) -> capnp::Result<()> {
        let batch = read_observability_batch(params.get()?.get_batch()?)?;
        let outcome = self.inner.logs(batch).await;
        write_observability_reply(results.get().init_result(), &outcome)
    }

    async fn traces(
        self: Rc<Self>,
        params: destination_capnp::TracesParams,
        mut results: destination_capnp::TracesResults,
    ) -> capnp::Result<()> {
        let batch = read_observability_batch(params.get()?.get_batch()?)?;
        let outcome = self.inner.traces(batch).await;
        write_observability_reply(results.get().init_result(), &outcome)
    }

    async fn metrics(
        self: Rc<Self>,
        params: destination_capnp::MetricsParams,
        mut results: destination_capnp::MetricsResults,
    ) -> capnp::Result<()> {
        let batch = read_observability_batch(params.get()?.get_batch()?)?;
        let outcome = self.inner.metrics(batch).await;
        write_observability_reply(results.get().init_result(), &outcome)
    }
}

/// Host-side client for a plugin's `observabilityDestination` entrypoint.
#[derive(Clone)]
pub struct ObservabilityDestinationClient {
    /// The guest's capability.
    client: destination_capnp::Client,
}

impl ObservabilityDestinationClient {
    /// Wraps the `Entrypoints.observabilityDestination` capability.
    #[must_use]
    pub fn new(client: destination_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl ObservabilityDestination for ObservabilityDestinationClient {
    /// Asks the plugin whether it can reach its platform.
    ///
    /// # Errors
    ///
    /// The plugin's error or the RPC error.
    async fn health(&self) -> Result<HealthOk> {
        let reply = self
            .client
            .health_request()
            .send()
            .promise
            .await
            .map_err(from_capnp)?;
        super::read_health_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
    }

    /// Sends one batch of log records.
    ///
    /// # Errors
    ///
    /// The plugin's error or the RPC error.
    async fn logs(&self, batch: ObservabilityBatch) -> Result<ObservabilityOutcome> {
        let mut call = self.client.logs_request();
        write_observability_batch(call.get().init_batch(), &batch).map_err(from_capnp)?;
        let reply = call.send().promise.await.map_err(from_capnp)?;
        read_observability_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
        .map_err(from_capnp)?
    }

    /// Sends one batch of spans.
    ///
    /// # Errors
    ///
    /// The plugin's error or the RPC error.
    async fn traces(&self, batch: ObservabilityBatch) -> Result<ObservabilityOutcome> {
        let mut call = self.client.traces_request();
        write_observability_batch(call.get().init_batch(), &batch).map_err(from_capnp)?;
        let reply = call.send().promise.await.map_err(from_capnp)?;
        read_observability_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
        .map_err(from_capnp)?
    }

    /// Sends one batch of metric data points.
    ///
    /// # Errors
    ///
    /// The plugin's error or the RPC error.
    async fn metrics(&self, batch: ObservabilityBatch) -> Result<ObservabilityOutcome> {
        let mut call = self.client.metrics_request();
        write_observability_batch(call.get().init_batch(), &batch).map_err(from_capnp)?;
        let reply = call.send().promise.await.map_err(from_capnp)?;
        read_observability_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
        .map_err(from_capnp)?
    }
}
