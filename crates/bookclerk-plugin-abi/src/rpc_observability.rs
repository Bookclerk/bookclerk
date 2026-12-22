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
    read_observability_batch, read_observability_hot_reply, read_observability_hot_request,
    read_observability_query, read_observability_query_reply, read_observability_reply,
    write_observability_batch, write_observability_hot_reply, write_observability_hot_request,
    write_observability_query, write_observability_query_reply, write_observability_reply,
    ObservabilityBatch, ObservabilityHotReply, ObservabilityHotRequest, ObservabilityOutcome,
    ObservabilityQuery, ObservabilityRows,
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

    async fn data_points(
        self: Rc<Self>,
        params: destination_capnp::DataPointsParams,
        mut results: destination_capnp::DataPointsResults,
    ) -> capnp::Result<()> {
        let batch = read_observability_batch(params.get()?.get_batch()?)?;
        let outcome = self.inner.data_points(batch).await;
        write_observability_reply(results.get().init_result(), &outcome)
    }

    async fn tail(
        self: Rc<Self>,
        params: destination_capnp::TailParams,
        mut results: destination_capnp::TailResults,
    ) -> capnp::Result<()> {
        let batch = read_observability_batch(params.get()?.get_batch()?)?;
        let outcome = self.inner.tail(batch).await;
        write_observability_reply(results.get().init_result(), &outcome)
    }

    async fn query(
        self: Rc<Self>,
        params: destination_capnp::QueryParams,
        mut results: destination_capnp::QueryResults,
    ) -> capnp::Result<()> {
        let request = read_observability_query(params.get()?.get_request()?)?;
        let rows = self.inner.query(request).await;
        write_observability_query_reply(results.get().init_result(), &rows)
    }

    async fn hot_rows(
        self: Rc<Self>,
        params: destination_capnp::HotRowsParams,
        mut results: destination_capnp::HotRowsResults,
    ) -> capnp::Result<()> {
        let request = read_observability_hot_request(params.get()?.get_request()?)?;
        let reply = self
            .inner
            .hot_rows(request)
            .await
            .unwrap_or_else(ObservabilityHotReply::Err);
        write_observability_hot_reply(results.get().init_result(), &reply)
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

    /// Hands one batch of plugins' custom data points to a local store.
    ///
    /// # Errors
    ///
    /// The plugin's error or the RPC error.
    async fn data_points(&self, batch: ObservabilityBatch) -> Result<ObservabilityOutcome> {
        let mut call = self.client.data_points_request();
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

    /// Hands one batch of tail items to a tail consumer.
    ///
    /// # Errors
    ///
    /// The plugin's error or the RPC error.
    async fn tail(&self, batch: ObservabilityBatch) -> Result<ObservabilityOutcome> {
        let mut call = self.client.tail_request();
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

    /// Runs one read-only query on a local store. The rows are the
    /// plugin's: the host checks them with
    /// [`crate::observability::checked_query_rows`] before using them.
    ///
    /// # Errors
    ///
    /// The plugin's error or the RPC error.
    async fn query(&self, request: ObservabilityQuery) -> Result<ObservabilityRows> {
        let mut call = self.client.query_request();
        write_observability_query(call.get().init_request(), &request).map_err(from_capnp)?;
        let reply = call.send().promise.await.map_err(from_capnp)?;
        read_observability_query_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
        .map_err(from_capnp)?
    }

    /// Asks a local store for the rows it holds in memory. The answer is
    /// the plugin's: the host checks it with
    /// [`crate::observability::checked_hot_rows`] before using it. Never
    /// answers [`ObservabilityHotReply::Err`]; that is the `Err` side.
    ///
    /// # Errors
    ///
    /// The plugin's error or the RPC error.
    async fn hot_rows(&self, request: ObservabilityHotRequest) -> Result<ObservabilityHotReply> {
        let mut call = self.client.hot_rows_request();
        write_observability_hot_request(call.get().init_request(), &request).map_err(from_capnp)?;
        let reply = call.send().promise.await.map_err(from_capnp)?;
        let reply = read_observability_hot_reply(
            reply
                .get()
                .map_err(from_capnp)?
                .get_result()
                .map_err(from_capnp)?,
        )
        .map_err(from_capnp)?;
        match reply {
            ObservabilityHotReply::Err(err) => Err(err),
            other => Ok(other),
        }
    }
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
mod tests {
    use super::*;
    use crate::generated::{ObservabilityPartial, ObservabilityRetry, ObservabilitySignal};
    use crate::PluginErrorCode;

    /// A destination that answers logs with a retry and traces with a
    /// partial success, and keeps the defaults for the rest.
    struct Platform;

    #[async_trait::async_trait(?Send)]
    impl ObservabilityDestination for Platform {
        async fn logs(&self, batch: ObservabilityBatch) -> Result<ObservabilityOutcome> {
            assert_eq!(batch.body, b"logs");
            Ok(ObservabilityOutcome::Retry(ObservabilityRetry {
                retry_after_ms: Some(1_500),
                message: Some("busy".into()),
            }))
        }

        async fn traces(&self, batch: ObservabilityBatch) -> Result<ObservabilityOutcome> {
            Ok(ObservabilityOutcome::Partial(ObservabilityPartial {
                rejected_records: u64::from(batch.record_count),
                message: None,
            }))
        }

        async fn query(&self, request: ObservabilityQuery) -> Result<ObservabilityRows> {
            Ok(ObservabilityRows {
                columns: vec!["sql".into(), "max".into()],
                rows: format!("[[{:?},{}]]", request.sql, request.max_rows).into_bytes(),
                truncated: true,
                omitted_keys: request.paged_out_keys,
            })
        }

        async fn data_points(&self, batch: ObservabilityBatch) -> Result<ObservabilityOutcome> {
            assert_eq!(batch.signal, ObservabilitySignal::DataPoints);
            Ok(ObservabilityOutcome::Ok)
        }

        async fn tail(&self, batch: ObservabilityBatch) -> Result<ObservabilityOutcome> {
            assert_eq!(batch.signal, ObservabilitySignal::Tail);
            Ok(ObservabilityOutcome::Failed(batch.body.len().to_string()))
        }

        async fn hot_rows(
            &self,
            request: ObservabilityHotRequest,
        ) -> Result<ObservabilityHotReply> {
            match request.max_bytes {
                0 => Err(crate::PluginError::invalid_params("no room")),
                1 => Ok(ObservabilityHotReply::PagedOut),
                2 => Ok(ObservabilityHotReply::PagedOutFiles(
                    crate::generated::ObservabilityPagedOutFiles {
                        keys: vec!["after:0a-1".into()],
                    },
                )),
                _ => Ok(ObservabilityHotReply::Rows(
                    crate::generated::ObservabilityHotRows {
                        tables: vec![crate::generated::ObservabilityHotTable {
                            table: request.tables.join(","),
                            parquet: b"PAR1".to_vec(),
                        }],
                        skip_keys: vec!["k".into()],
                    },
                )),
            }
        }
    }

    /// A destination that keeps every default.
    struct Defaults;

    #[async_trait::async_trait(?Send)]
    impl ObservabilityDestination for Defaults {}

    /// A host-side client for `inner`.
    fn client_for(inner: Arc<dyn ObservabilityDestination>) -> ObservabilityDestinationClient {
        ObservabilityDestinationClient::new(capnp_rpc::new_client(ObservabilityDestinationServer {
            inner,
        }))
    }

    /// A batch of `signal` with `body`.
    fn batch(signal: ObservabilitySignal, body: &[u8]) -> ObservabilityBatch {
        ObservabilityBatch {
            signal,
            body: body.to_vec(),
            record_count: 4,
            attempt: 1,
            ..ObservabilityBatch::default()
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn batches_and_replies_cross_the_connection() {
        let local = tokio::task::LocalSet::new();
        local
            .run_until(async {
                let client = client_for(Arc::new(Platform));
                assert!(client.health().await.expect("healthy").ok);
                assert_eq!(
                    client
                        .logs(batch(ObservabilitySignal::Logs, b"logs"))
                        .await
                        .expect("answered"),
                    ObservabilityOutcome::Retry(ObservabilityRetry {
                        retry_after_ms: Some(1_500),
                        message: Some("busy".into()),
                    })
                );
                assert_eq!(
                    client
                        .traces(batch(ObservabilitySignal::Traces, b"spans"))
                        .await
                        .expect("answered"),
                    ObservabilityOutcome::Partial(ObservabilityPartial {
                        rejected_records: 4,
                        message: None,
                    })
                );
                let unsupported = client
                    .metrics(batch(ObservabilitySignal::Metrics, b"points"))
                    .await
                    .expect_err("no metrics handler");
                assert_eq!(unsupported.code, PluginErrorCode::Unsupported);
                assert_eq!(
                    client
                        .data_points(batch(ObservabilitySignal::DataPoints, b"points"))
                        .await
                        .expect("kept"),
                    ObservabilityOutcome::Ok
                );
                let not_a_store = client_for(Arc::new(Defaults))
                    .data_points(batch(ObservabilitySignal::DataPoints, b"points"))
                    .await
                    .expect_err("not a store");
                assert_eq!(not_a_store.code, PluginErrorCode::Unsupported);
                assert_eq!(
                    client
                        .tail(batch(ObservabilitySignal::Tail, b"[{}]"))
                        .await
                        .expect("answered"),
                    ObservabilityOutcome::Failed("4".into())
                );
                let not_a_consumer = client_for(Arc::new(Defaults))
                    .tail(batch(ObservabilitySignal::Tail, b"[]"))
                    .await
                    .expect_err("not a tail consumer");
                assert_eq!(not_a_consumer.code, PluginErrorCode::Unsupported);

                let rows = client
                    .query(ObservabilityQuery {
                        sql: "SELECT 1".into(),
                        max_rows: 5,
                        paged_out_keys: vec!["k".into()],
                        ..ObservabilityQuery::default()
                    })
                    .await
                    .expect("rows");
                assert_eq!(rows.rows, br#"[["SELECT 1",5]]"#);
                assert!(rows.truncated);
                assert_eq!(rows.omitted_keys, ["k"]);

                let ask = |max_bytes| ObservabilityHotRequest {
                    tables: vec!["logs".into()],
                    max_bytes,
                    ..ObservabilityHotRequest::default()
                };
                let ObservabilityHotReply::Rows(hot) =
                    client.hot_rows(ask(10)).await.expect("rows")
                else {
                    panic!("rows expected");
                };
                assert_eq!(hot.tables[0].table, "logs");
                assert_eq!(hot.skip_keys, ["k"]);
                assert_eq!(
                    client.hot_rows(ask(1)).await.expect("paged"),
                    ObservabilityHotReply::PagedOut
                );
                let ObservabilityHotReply::PagedOutFiles(files) =
                    client.hot_rows(ask(2)).await.expect("paged")
                else {
                    panic!("named files expected");
                };
                assert_eq!(files.keys, ["after:0a-1"]);
                assert_eq!(
                    client.hot_rows(ask(0)).await.expect_err("refused").code,
                    PluginErrorCode::InvalidParams
                );

                let defaults = client_for(Arc::new(Defaults));
                assert_eq!(
                    defaults
                        .hot_rows(ask(10))
                        .await
                        .expect_err("not a store")
                        .code,
                    PluginErrorCode::Unsupported
                );
                assert!(defaults.health().await.expect("healthy").ok);
                assert_eq!(
                    defaults
                        .query(ObservabilityQuery::default())
                        .await
                        .expect_err("not a store")
                        .code,
                    PluginErrorCode::Unsupported
                );
                for (signal, result) in [
                    (
                        ObservabilitySignal::Logs,
                        defaults.logs(batch(ObservabilitySignal::Logs, b"")).await,
                    ),
                    (
                        ObservabilitySignal::Traces,
                        defaults
                            .traces(batch(ObservabilitySignal::Traces, b""))
                            .await,
                    ),
                ] {
                    assert_eq!(
                        result.expect_err("unsupported").code,
                        PluginErrorCode::Unsupported,
                        "{signal:?}"
                    );
                }
            })
            .await;
    }
}
