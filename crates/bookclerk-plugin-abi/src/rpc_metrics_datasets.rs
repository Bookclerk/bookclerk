//! Cap'n Proto glue for `[[metrics.datasets]]` bindings: the
//! `MetricsDataset` the host serves and the guest calls.
//!
//! Both directions apply [`crate::metrics_datasets::check_data_points`]
//! before a write crosses the wire, so a guest learns of a refused point
//! without a round trip and the host never takes one past the limits.

use std::rc::Rc;
use std::sync::Arc;

use super::from_capnp;
use crate::generated::{
    read_data_point, read_write_data_points_reply, write_data_point, write_write_data_points_reply,
};
use crate::metrics_datasets::{check_data_points, MAX_DATA_POINTS_PER_INVOCATION};
use crate::plugin_capnp::metrics_dataset as metrics_dataset_capnp;
use crate::{DataPoint, DataPointsWritten, LimitExceeded, MetricsDataset, PluginError, Result};

/// Host-side server for one [`MetricsDataset`] handed to a guest on
/// `Bindings.metricsDatasets`. Every call is checked against the
/// per-point limits and the per-call cap here; the SDKs count an
/// invocation's calls, and the host implementation's per-minute sampling
/// bounds the rest.
pub(super) struct MetricsDatasetServer {
    /// Host implementation (sampling, the metrics pipeline).
    pub(super) inner: Arc<dyn MetricsDataset>,
}

impl metrics_dataset_capnp::Server for MetricsDatasetServer {
    async fn write_data_points(
        self: Rc<Self>,
        params: metrics_dataset_capnp::WriteDataPointsParams,
        mut results: metrics_dataset_capnp::WriteDataPointsResults,
    ) -> capnp::Result<()> {
        let list = params.get()?.get_points()?;
        let outcome = if list.len() > MAX_DATA_POINTS_PER_INVOCATION {
            // Refuse before decoding: the count alone settles it.
            Err(PluginError::limit_exceeded(LimitExceeded::new(
                "maxDataPointsPerInvocation",
                u64::from(MAX_DATA_POINTS_PER_INVOCATION),
                u64::from(list.len()),
            )))
        } else {
            let points = list
                .iter()
                .map(read_data_point)
                .collect::<capnp::Result<Vec<_>>>()?;
            match check_data_points(&points, 0) {
                Ok(()) => self.inner.write_data_points(points).await,
                Err(err) => Err(err),
            }
        };
        write_write_data_points_reply(results.get().init_result(), &outcome)
    }
}

/// Guest-side client for a host `[[metrics.datasets]]` binding
/// ([`MetricsDataset`]). Points are checked before they leave.
#[derive(Clone)]
pub struct MetricsDatasetClient {
    /// The host's `MetricsDataset` capability.
    client: metrics_dataset_capnp::Client,
}

impl MetricsDatasetClient {
    /// Wraps a `MetricsDataset` capability client.
    ///
    /// # Arguments
    ///
    /// * `client` - The host's `MetricsDataset` capability.
    ///
    /// # Returns
    ///
    /// The typed client.
    #[must_use]
    pub fn new(client: metrics_dataset_capnp::Client) -> Self {
        Self { client }
    }
}

#[async_trait::async_trait(?Send)]
impl MetricsDataset for MetricsDatasetClient {
    async fn write_data_points(&self, points: Vec<DataPoint>) -> Result<DataPointsWritten> {
        check_data_points(&points, 0)?;
        let mut req = self.client.write_data_points_request();
        {
            let count = u32::try_from(points.len()).unwrap_or(u32::MAX);
            let mut list = req.get().init_points(count);
            for (i, point) in points.iter().enumerate() {
                write_data_point(
                    list.reborrow().get(u32::try_from(i).unwrap_or(u32::MAX)),
                    point,
                )
                .map_err(from_capnp)?;
            }
        }
        let reply = req.send().promise.await.map_err(from_capnp)?;
        let result = reply
            .get()
            .map_err(from_capnp)?
            .get_result()
            .map_err(from_capnp)?;
        read_write_data_points_reply(result).map_err(from_capnp)?
    }
}
