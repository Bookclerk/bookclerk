//! Host-served `[[metrics.datasets]]` bindings: a plugin writes data
//! points (Workers Analytics Engine's `writeDataPoint`) and the host turns
//! them into metrics.
//!
//! A binding is handed out only when the manifest declares it and the
//! operator approved `metrics:<BINDING>`. Each call is checked against the
//! per-point limits and the per-call cap (the SDKs also count an
//! invocation's calls; the host bounds the rest with the per-minute
//! sampling below). Blobs past the declared names are dropped; text blobs
//! are redacted like any log field; byte blobs become lowercase hex. The points then go to the
//! observability tap ([`bookclerk_config::telemetry_tap`]), which the daemon's
//! pipeline aggregates into OTLP metrics, or nowhere when no metrics
//! destination wants them.
//!
//! One session keeps [`DATA_POINTS_PER_MINUTE`] points a minute in full.
//! Past that it keeps an equitable sample per index (the point's sampling
//! key, never sent as an attribute): every index gets a fair share of the
//! minute, and a busy index keeps one point in each run of a power-of-two
//! interval, which the kept point carries as its weight. A hard cap of
//! [`HARD_CAP_FACTOR`] times the budget drops the rest of the minute.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use bookclerk_config::telemetry_tap::{
    send_data_points, wants_data_points, TapAggregation, TapDataPoint, TapDataset, TapDouble,
};
use bookclerk_plugin_abi::metrics_datasets::{check_data_points, DATA_POINTS_PER_MINUTE};
use bookclerk_plugin_abi::{
    DataPoint, DataPointValue, DataPointsWritten, MetricsDataset, PluginError,
};
use bookclerk_plugin_manifest::DatasetAggregation;

use crate::consent::{metrics_dataset_granted, PluginGrant};
use crate::PluginManifest;

/// Plugin ABI result (the wire error the guest receives).
type Result<T> = std::result::Result<T, PluginError>;

/// The window the sampling budget counts over.
const WINDOW: Duration = Duration::from_secs(60);

/// Past this many times [`DATA_POINTS_PER_MINUTE`], the rest of the minute
/// is dropped rather than sampled.
pub const HARD_CAP_FACTOR: u32 = 4;

/// Distinct indexes a session tells apart in one minute; later ones share
/// one sampling key.
const MAX_INDEXES: usize = 1024;

/// One session's sampling state.
#[derive(Debug)]
struct Sampler {
    /// When the current minute started.
    started: Instant,
    /// Points kept this minute.
    kept: u32,
    /// Points seen this minute per dataset and index.
    seen: HashMap<(usize, Vec<u8>), u64>,
}

impl Sampler {
    /// A sampler whose first minute starts at `now`.
    fn new(now: Instant) -> Self {
        Self {
            started: now,
            kept: 0,
            seen: HashMap::new(),
        }
    }

    /// Whether to keep the next point of `dataset` with sampling key
    /// `index`, seen at `now`.
    ///
    /// # Returns
    ///
    /// The weight of the kept point (1, or a power of two once sampling),
    /// or `None` to drop it.
    fn admit(&mut self, dataset: usize, index: &[u8], now: Instant) -> Option<u32> {
        if now.duration_since(self.started) >= WINDOW {
            *self = Self::new(now);
        }
        let key = if self.seen.len() < MAX_INDEXES
            || self.seen.contains_key(&(dataset, index.to_vec()))
        {
            (dataset, index.to_vec())
        } else {
            (usize::MAX, Vec::new())
        };
        let seen = {
            let slot = self.seen.entry(key).or_insert(0);
            *slot = slot.saturating_add(1);
            *slot
        };
        if self.kept < DATA_POINTS_PER_MINUTE {
            self.kept += 1;
            return Some(1);
        }
        if self.kept >= DATA_POINTS_PER_MINUTE.saturating_mul(HARD_CAP_FACTOR) {
            return None;
        }
        let interval = sample_interval(seen, self.fair_share());
        if seen % u64::from(interval) != 0 {
            return None;
        }
        self.kept += 1;
        Some(interval)
    }

    /// Each index's share of the minute: the budget over the indexes seen,
    /// rounded down to a power of two, at least 1.
    fn fair_share(&self) -> u64 {
        let indexes = u64::try_from(self.seen.len().max(1)).unwrap_or(u64::MAX);
        let share = (u64::from(DATA_POINTS_PER_MINUTE) / indexes).max(1);
        1 << share.ilog2()
    }
}

/// The power-of-two interval for the `seen`th point of an index whose fair
/// share is `share` points: 1 while within the share, then doubling each
/// time the count doubles past it.
fn sample_interval(seen: u64, share: u64) -> u32 {
    if seen <= share {
        return 1;
    }
    let ratio = seen.div_ceil(share.max(1));
    let interval = ratio.next_power_of_two();
    u32::try_from(interval).unwrap_or(1 << 31)
}

/// Nanoseconds since the Unix epoch.
fn unix_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
}

/// The tap's form of a manifest aggregation.
fn tap_aggregation(aggregation: DatasetAggregation) -> TapAggregation {
    match aggregation {
        DatasetAggregation::Sum => TapAggregation::Sum,
        DatasetAggregation::Histogram => TapAggregation::Histogram,
        DatasetAggregation::LastValue => TapAggregation::LastValue,
        DatasetAggregation::Max => TapAggregation::Max,
    }
}

/// The granted `[[metrics.datasets]]` bindings of one session.
#[derive(Clone)]
pub struct HostDatasets {
    /// Binding name and dataset, in manifest order.
    datasets: Vec<(String, Arc<TapDataset>)>,
    /// The session's sampling state, shared by its bindings.
    sampler: Arc<Mutex<Sampler>>,
}

impl HostDatasets {
    /// The bindings `grant` approves for `manifest`.
    ///
    /// # Arguments
    ///
    /// * `plugin_key` - The plugin key, sent as the `bookclerk.plugin`
    ///   attribute.
    /// * `manifest` - The installed manifest.
    /// * `grant` - The effective grant.
    ///
    /// # Returns
    ///
    /// `None` when no dataset is declared and approved.
    #[must_use]
    pub fn new(plugin_key: &str, manifest: &PluginManifest, grant: &PluginGrant) -> Option<Self> {
        let datasets: Vec<(String, Arc<TapDataset>)> = manifest
            .metrics
            .datasets
            .iter()
            .filter(|row| metrics_dataset_granted(grant, &row.binding))
            .map(|row| {
                let dataset = TapDataset {
                    plugin_id: manifest.id.clone(),
                    plugin_key: plugin_key.to_string(),
                    dataset: row.dataset.clone(),
                    blobs: row.blobs.clone(),
                    doubles: row
                        .doubles
                        .iter()
                        .map(|double| TapDouble {
                            name: double.name.clone(),
                            aggregation: tap_aggregation(double.aggregation),
                            unit: double.unit.clone(),
                        })
                        .collect(),
                };
                (row.binding.clone(), Arc::new(dataset))
            })
            .collect();
        (!datasets.is_empty()).then(|| Self {
            datasets,
            sampler: Arc::new(Mutex::new(Sampler::new(Instant::now()))),
        })
    }

    /// One binding per granted dataset, by binding name.
    #[must_use]
    pub fn bindings(&self) -> Vec<(String, Arc<dyn MetricsDataset>)> {
        self.datasets
            .iter()
            .enumerate()
            .map(|(position, (binding, dataset))| {
                let served: Arc<dyn MetricsDataset> = Arc::new(GrantedDataset {
                    position,
                    dataset: Arc::clone(dataset),
                    sampler: Arc::clone(&self.sampler),
                });
                (binding.clone(), served)
            })
            .collect()
    }
}

/// One served dataset binding.
struct GrantedDataset {
    /// Position among the session's datasets: part of the sampling key.
    position: usize,
    /// The dataset.
    dataset: Arc<TapDataset>,
    /// The session's sampling state.
    sampler: Arc<Mutex<Sampler>>,
}

/// The tap's form of one blob: redacted text, hex bytes, or `None`.
///
/// Bytes that read as UTF-8 text holding something redaction removes are
/// sent as that redacted text, so a secret written as an `ArrayBuffer`
/// does not leave as hex the redaction patterns cannot see.
fn blob_text(name: &str, value: &DataPointValue) -> Option<String> {
    match value {
        DataPointValue::Null => None,
        DataPointValue::Text(text) => Some(bookclerk_config::redact_field_value(name, text)),
        DataPointValue::Bytes(bytes) => Some(
            std::str::from_utf8(bytes)
                .ok()
                .map(|text| (text, bookclerk_config::redact_field_value(name, text)))
                .filter(|(text, redacted)| redacted != text)
                .map_or_else(|| hex::encode(bytes), |(_, redacted)| redacted),
        ),
    }
}

/// The sampling key of a point: its index's bytes, empty when it has none.
fn index_key(point: &DataPoint) -> Vec<u8> {
    match point.indexes.first() {
        None | Some(DataPointValue::Null) => Vec::new(),
        Some(DataPointValue::Text(text)) => text.as_bytes().to_vec(),
        Some(DataPointValue::Bytes(bytes)) => bytes.clone(),
    }
}

impl GrantedDataset {
    /// The kept points of `points`, in the tap's form.
    fn sample(&self, points: &[DataPoint], now: Instant) -> Vec<TapDataPoint> {
        let time = unix_nanos();
        let mut sampler = self.sampler.lock().unwrap_or_else(PoisonError::into_inner);
        points
            .iter()
            .filter_map(|point| {
                let weight = sampler.admit(self.position, &index_key(point), now)?;
                // Only the blobs the manifest names leave the machine: the
                // operator approved those attribute names, and no others.
                let blobs = point
                    .blobs
                    .iter()
                    .zip(&self.dataset.blobs)
                    .map(|(value, name)| blob_text(name, value))
                    .collect();
                Some(TapDataPoint {
                    time_unix_nano: time,
                    blobs,
                    doubles: point.doubles.clone(),
                    index: point
                        .indexes
                        .first()
                        .and_then(|index| blob_text("index1", index)),
                    sample_interval: weight,
                })
            })
            .collect()
    }
}

#[async_trait(?Send)]
impl MetricsDataset for GrantedDataset {
    async fn write_data_points(&self, points: Vec<DataPoint>) -> Result<DataPointsWritten> {
        check_data_points(&points, 0)?;
        let accepted = u32::try_from(points.len()).unwrap_or(u32::MAX);
        if wants_data_points() {
            let kept = self.sample(&points, Instant::now());
            send_data_points(&self.dataset, kept);
        }
        Ok(DataPointsWritten { accepted })
    }
}

#[cfg(test)]
#[path = "metrics_dataset_tests.rs"]
mod tests;
