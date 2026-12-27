//! Custom metrics: data points plugins write to their
//! `[[metrics.datasets]]` bindings, aggregated into OTLP metrics.
//!
//! The binding has Workers Analytics Engine's shape (blobs, doubles and an
//! index per point); the host has no SQL store for raw points, so each
//! dataset becomes metrics instead:
//!
//! - every double is a metric named `<dataset>.<name>`, aggregated the way
//!   the manifest row says (a sum, a histogram, the last value or the
//!   interval's largest value); a double past the declared ones is a sum
//!   named `<dataset>.double<N>`;
//! - the blobs are the attributes, named by the row (`blob<N>` past the
//!   declared names), beside `bookclerk.plugin`;
//! - `<dataset>.data_points` counts the points written.
//!
//! A sampled point stands for `sample_interval` written ones, so sums,
//! counts and histogram buckets are weighted by it.
//!
//! A histogram keeps explicit buckets. While a destination asks for
//! exponential ones in a temporality
//! ([`DatasetMetrics::keep_exponential`]), that temporality's histograms
//! keep those as well.
//!
//! Cardinality is bounded: each dataset keeps at most
//! [`MAX_DATASET_SERIES`] attribute sets per temporality, the process at
//! most [`MAX_TOTAL_SERIES`] and [`MAX_SERIES_KEY_BYTES`] of attribute
//! text. Points of a set past a limit fold into one series per dataset
//! with `otel.metric.overflow = true`, as the OpenTelemetry SDKs do.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use bookclerk_config::telemetry_tap::{TapAggregation, TapDataPoint, TapDataset};
use bookclerk_plugin_manifest::{HistogramKind, TemporalityKind};
use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
use opentelemetry_proto::tonic::common::v1::{any_value, AnyValue, InstrumentationScope, KeyValue};
use opentelemetry_proto::tonic::metrics::v1::{
    metric, number_data_point, AggregationTemporality, ExponentialHistogram as OtlpExponential,
    Gauge, Histogram, HistogramDataPoint, Metric, NumberDataPoint, ResourceMetrics, ScopeMetrics,
    Sum,
};

use crate::exponential::{ExponentialHistogram, MAX_BUCKETS};
use crate::record::PLUGIN_ATTRIBUTE;
use crate::settings::Redaction;

/// Most attribute sets one dataset keeps per temporality.
/// The ABI's `maxDatasetSeries`; a test keeps the two equal.
pub const MAX_DATASET_SERIES: usize = 1000;

/// Most attribute sets every dataset of the process keeps together, per
/// temporality.
pub const MAX_TOTAL_SERIES: usize = 16_000;

/// Most bytes of attribute text every dataset of the process keeps
/// together, per temporality.
pub const MAX_SERIES_KEY_BYTES: usize = 8 * 1024 * 1024;

/// Attribute marking the series that holds points past a cardinality
/// limit.
pub const OVERFLOW_ATTRIBUTE: &str = "otel.metric.overflow";

/// Suffix of the metric counting a dataset's points.
pub const POINTS_METRIC: &str = "data_points";

/// Explicit histogram bounds, OpenTelemetry's defaults.
const HISTOGRAM_BOUNDS: [f64; 15] = [
    0.0, 5.0, 10.0, 25.0, 50.0, 75.0, 100.0, 250.0, 500.0, 750.0, 1000.0, 2500.0, 5000.0, 7500.0,
    10000.0,
];

/// Buckets of a histogram: one per bound plus the overflow bucket.
const HISTOGRAM_BUCKETS: usize = HISTOGRAM_BOUNDS.len() + 1;

/// Exponential histograms per temporality that may keep [`MAX_BUCKETS`]
/// buckets per sign; the ones after them keep [`COARSE_BUCKETS`]. Series
/// times doubles would otherwise allow some 300,000 of the full size.
const FULL_EXPONENTIAL_HISTOGRAMS: usize = 8_000;

/// Buckets per sign of the exponential histograms past
/// [`FULL_EXPONENTIAL_HISTOGRAMS`]: about what the explicit ones have.
const COARSE_BUCKETS: u16 = 20;

/// Whether a temporality's histograms keep exponential buckets, and how
/// many do.
#[derive(Debug, Clone, Copy, Default)]
struct ExponentialKeeper {
    /// Whether a destination asks for them.
    wanted: bool,
    /// Exponential histograms kept now.
    kept: usize,
}

impl ExponentialKeeper {
    /// A histogram starting at `start`, or `None` when nobody asks for one.
    fn open(&mut self, start: u64) -> Option<Box<ExponentialHistogram>> {
        self.wanted.then(|| {
            self.kept = self.kept.saturating_add(1);
            let buckets = if self.kept <= FULL_EXPONENTIAL_HISTOGRAMS {
                MAX_BUCKETS
            } else {
                COARSE_BUCKETS
            };
            Box::new(ExponentialHistogram::new(start, buckets))
        })
    }
}

/// A dataset: one plugin key and dataset name.
type DatasetKey = (String, String);

/// A series: the blob values in position order.
type SeriesKey = Vec<Option<String>>;

/// The aggregation state of one double in one series.
#[derive(Debug, Clone)]
enum DoubleState {
    /// Weighted running sum.
    Sum(f64),
    /// Weighted distribution.
    Histogram {
        /// Weighted count.
        count: u64,
        /// Weighted sum.
        sum: f64,
        /// Smallest value.
        min: f64,
        /// Largest value.
        max: f64,
        /// Weighted count per bucket.
        buckets: Box<[u64; HISTOGRAM_BUCKETS]>,
        /// The same values in exponential buckets, since a destination
        /// first asked for them.
        exponential: Option<Box<ExponentialHistogram>>,
    },
    /// The latest value and when it was written.
    Last {
        /// Value.
        value: f64,
        /// Nanoseconds since the Unix epoch.
        time: u64,
    },
    /// The interval's largest value, `None` before the first point of it.
    Max(Option<f64>),
}

impl DoubleState {
    /// An empty state for `aggregation`.
    fn new(aggregation: TapAggregation) -> Self {
        match aggregation {
            TapAggregation::Sum => Self::Sum(0.0),
            TapAggregation::Histogram => Self::Histogram {
                count: 0,
                sum: 0.0,
                min: f64::INFINITY,
                max: f64::NEG_INFINITY,
                buckets: Box::new([0; HISTOGRAM_BUCKETS]),
                exponential: None,
            },
            TapAggregation::LastValue => Self::Last {
                value: 0.0,
                time: 0,
            },
            TapAggregation::Max => Self::Max(None),
        }
    }

    /// Adds one value that stands for `weight` written ones.
    fn record(&mut self, value: f64, weight: u32, time: u64, keeper: &mut ExponentialKeeper) {
        let weighted = finite(value * f64::from(weight));
        match self {
            Self::Sum(sum) => *sum = finite(*sum + weighted),
            Self::Histogram {
                count,
                sum,
                min,
                max,
                buckets,
                exponential,
            } => {
                if exponential.is_none() {
                    *exponential = keeper.open(time);
                }
                if let Some(exponential) = exponential {
                    exponential.record(value, weight);
                }
                *count = count.saturating_add(u64::from(weight));
                *sum = finite(*sum + weighted);
                *min = min.min(value);
                *max = max.max(value);
                let at = HISTOGRAM_BOUNDS
                    .iter()
                    .position(|bound| value <= *bound)
                    .unwrap_or(HISTOGRAM_BOUNDS.len());
                if let Some(bucket) = buckets.get_mut(at) {
                    *bucket = bucket.saturating_add(u64::from(weight));
                }
            }
            Self::Last {
                value: last,
                time: at,
            } => {
                if time >= *at {
                    *last = value;
                    *at = time;
                }
            }
            Self::Max(max) => *max = Some(max.map_or(value, |max| max.max(value))),
        }
    }

    /// The aggregation this state keeps.
    fn aggregation(&self) -> TapAggregation {
        match self {
            Self::Sum(_) => TapAggregation::Sum,
            Self::Histogram { .. } => TapAggregation::Histogram,
            Self::Last { .. } => TapAggregation::LastValue,
            Self::Max(_) => TapAggregation::Max,
        }
    }

    /// Folds `other`, a state of the same aggregation, into this one.
    fn merge(&mut self, other: &Self) {
        match (self, other) {
            (Self::Sum(sum), Self::Sum(more)) => *sum = finite(*sum + more),
            (
                Self::Histogram {
                    count,
                    sum,
                    min,
                    max,
                    buckets,
                    exponential,
                },
                Self::Histogram {
                    count: more_count,
                    sum: more_sum,
                    min: more_min,
                    max: more_max,
                    buckets: more_buckets,
                    exponential: more_exponential,
                },
            ) => {
                match (exponential.as_mut(), more_exponential) {
                    (Some(mine), Some(more)) => mine.merge(more),
                    (None, more) => exponential.clone_from(more),
                    (Some(_), None) => {}
                }
                *count = count.saturating_add(*more_count);
                *sum = finite(*sum + more_sum);
                *min = min.min(*more_min);
                *max = max.max(*more_max);
                for (bucket, more) in buckets.iter_mut().zip(more_buckets.iter()) {
                    *bucket = bucket.saturating_add(*more);
                }
            }
            (
                Self::Last { value, time },
                Self::Last {
                    value: more,
                    time: more_time,
                },
            ) => {
                if *more_time >= *time {
                    *value = *more;
                    *time = *more_time;
                }
            }
            (Self::Max(max), Self::Max(more)) => {
                *max = match (*max, *more) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (a, b) => a.or(b),
                };
            }
            // Every series of a dataset uses the dataset's aggregations.
            (Self::Sum(_) | Self::Histogram { .. } | Self::Last { .. } | Self::Max(_), _) => {}
        }
    }

    /// Whether the state has something to report.
    fn has_value(&self) -> bool {
        match self {
            Self::Sum(_) => true,
            Self::Histogram { count, .. } => *count > 0,
            Self::Last { time, .. } => *time > 0,
            Self::Max(max) => max.is_some(),
        }
    }
}

/// `value`, saturated to the largest finite value of its sign.
pub(crate) fn finite(value: f64) -> f64 {
    if value.is_finite() {
        value
    } else if value.is_sign_negative() {
        f64::MIN
    } else {
        f64::MAX
    }
}

/// The aggregation state of one series.
#[derive(Debug, Clone)]
struct Series {
    /// When the series started, in nanoseconds since the Unix epoch.
    start: u64,
    /// Weighted count of the points written.
    points: u64,
    /// One state per double position seen, `None` for a position no point
    /// has filled yet.
    doubles: Vec<Option<DoubleState>>,
}

impl Series {
    /// An empty series starting at `start`.
    fn new(start: u64) -> Self {
        Self {
            start,
            points: 0,
            doubles: Vec::new(),
        }
    }

    /// Adds one point of `dataset`.
    fn record(
        &mut self,
        dataset: &TapDataset,
        point: &TapDataPoint,
        keeper: &mut ExponentialKeeper,
    ) {
        self.points = self.points.saturating_add(u64::from(point.sample_interval));
        if self.doubles.len() < point.doubles.len() {
            self.doubles.resize(point.doubles.len(), None);
        }
        for (at, value) in point.doubles.iter().enumerate() {
            let Some(slot) = self.doubles.get_mut(at) else {
                continue;
            };
            let aggregation = aggregation_of(dataset, at);
            // A plugin update that changes a double's aggregation starts its
            // state afresh, so the series keeps being exported.
            if slot
                .as_ref()
                .is_some_and(|state| state.aggregation() != aggregation)
            {
                *slot = None;
            }
            slot.get_or_insert_with(|| DoubleState::new(aggregation))
                .record(*value, point.sample_interval, point.time_unix_nano, keeper);
        }
    }

    /// Folds `other` into this series.
    fn merge(&mut self, other: &Self) {
        self.start = self.start.min(other.start);
        self.points = self.points.saturating_add(other.points);
        if self.doubles.len() < other.doubles.len() {
            self.doubles.resize(other.doubles.len(), None);
        }
        for (mine, theirs) in self.doubles.iter_mut().zip(other.doubles.iter()) {
            match (mine.as_mut(), theirs) {
                (Some(mine), Some(theirs)) => mine.merge(theirs),
                (None, Some(theirs)) => *mine = Some(theirs.clone()),
                (_, None) => {}
            }
        }
    }

    /// Forgets the exponential buckets, which nobody asks for any more.
    fn drop_exponential(&mut self) {
        for state in self.doubles.iter_mut().flatten() {
            if let DoubleState::Histogram { exponential, .. } = state {
                *exponential = None;
            }
        }
    }

    /// Starts a new interval for the interval-scoped aggregations (the
    /// largest value).
    fn reset_interval(&mut self) {
        for state in self.doubles.iter_mut().flatten() {
            if let DoubleState::Max(max) = state {
                *max = None;
            }
        }
    }
}

/// How the double at position `at` (from 0) of `dataset` aggregates:
/// as declared, or a sum past the declared ones.
fn aggregation_of(dataset: &TapDataset, at: usize) -> TapAggregation {
    dataset
        .doubles
        .get(at)
        .map_or(TapAggregation::Sum, |double| double.aggregation)
}

/// The series of one dataset.
#[derive(Debug)]
struct DatasetState {
    /// The dataset's schema, as last written.
    schema: Arc<TapDataset>,
    /// Series by blob values.
    series: HashMap<SeriesKey, Series>,
    /// Points of attribute sets past a limit.
    overflow: Option<Series>,
}

/// Bytes of attribute text a series key keeps.
fn key_bytes(key: &SeriesKey) -> usize {
    key.iter()
        .map(|blob| blob.as_ref().map_or(0, String::len))
        .sum()
}

/// The series of every dataset for one temporality.
#[derive(Debug, Default)]
struct Aggregates {
    /// Datasets by plugin key and name.
    datasets: HashMap<DatasetKey, DatasetState>,
    /// Series kept across datasets.
    series: usize,
    /// Attribute text kept across datasets, in bytes.
    key_bytes: usize,
    /// Whether histograms keep exponential buckets.
    exponential: ExponentialKeeper,
}

impl Aggregates {
    /// Adds `points` of `dataset`.
    ///
    /// # Returns
    ///
    /// Whether the dataset overflowed for the first time.
    fn record(&mut self, dataset: &Arc<TapDataset>, points: &[TapDataPoint]) -> bool {
        let key = (dataset.plugin_key.clone(), dataset.dataset.clone());
        let state = self.datasets.entry(key).or_insert_with(|| DatasetState {
            schema: Arc::clone(dataset),
            series: HashMap::new(),
            overflow: None,
        });
        state.schema = Arc::clone(dataset);
        let mut first_overflow = false;
        for point in points {
            if let Some(series) = state.series.get_mut(&point.blobs) {
                series.record(dataset, point, &mut self.exponential);
                continue;
            }
            let bytes = key_bytes(&point.blobs);
            let fits = state.series.len() < MAX_DATASET_SERIES
                && self.series < MAX_TOTAL_SERIES
                && self.key_bytes.saturating_add(bytes) <= MAX_SERIES_KEY_BYTES;
            if fits {
                self.series += 1;
                self.key_bytes += bytes;
                let mut series = Series::new(point.time_unix_nano);
                series.record(dataset, point, &mut self.exponential);
                state.series.insert(point.blobs.clone(), series);
            } else {
                first_overflow |= state.overflow.is_none();
                state
                    .overflow
                    .get_or_insert_with(|| Series::new(point.time_unix_nano))
                    .record(dataset, point, &mut self.exponential);
            }
        }
        first_overflow
    }

    /// Every series of every dataset, the overflow ones included.
    fn all_series(&mut self) -> impl Iterator<Item = &mut Series> {
        self.datasets
            .values_mut()
            .flat_map(|dataset| dataset.series.values_mut().chain(dataset.overflow.as_mut()))
    }

    /// Starts or stops keeping exponential buckets. Stopping forgets the
    /// ones kept, so a later start has no gap in its counts.
    fn keep_exponential(&mut self, wanted: bool) {
        if self.exponential.wanted && !wanted {
            self.all_series().for_each(Series::drop_exponential);
            self.exponential.kept = 0;
        }
        self.exponential.wanted = wanted;
    }

    /// Takes everything recorded so far, leaving no series.
    fn take(&mut self) -> Self {
        let next = Self {
            exponential: ExponentialKeeper {
                wanted: self.exponential.wanted,
                kept: 0,
            },
            ..Self::default()
        };
        std::mem::replace(self, next)
    }
}

/// Every dataset's series, cumulative and delta.
#[derive(Debug)]
pub struct DatasetMetrics {
    /// The aggregation state.
    state: Mutex<State>,
}

/// [`DatasetMetrics`] state.
#[derive(Debug)]
struct State {
    /// Series since the process started.
    cumulative: Aggregates,
    /// Series since the last delta collection.
    delta: Aggregates,
    /// When the current delta interval started, in nanoseconds since the
    /// Unix epoch.
    delta_start: u64,
}

impl Default for DatasetMetrics {
    fn default() -> Self {
        Self::new(crate::record::nanos(std::time::SystemTime::now()))
    }
}

impl DatasetMetrics {
    /// No series yet; the first delta interval starts at `now`
    /// (nanoseconds since the Unix epoch).
    #[must_use]
    pub fn new(now: u64) -> Self {
        Self {
            state: Mutex::new(State {
                cumulative: Aggregates::default(),
                delta: Aggregates::default(),
                delta_start: now,
            }),
        }
    }

    /// Adds `points` one plugin wrote to `dataset`.
    ///
    /// # Returns
    ///
    /// Whether the dataset just passed a cardinality limit, so the caller
    /// warns once.
    pub fn record(&self, dataset: &Arc<TapDataset>, points: &[TapDataPoint]) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let cumulative = state.cumulative.record(dataset, points);
        let delta = state.delta.record(dataset, points);
        cumulative || delta
    }

    /// Chooses the temporalities whose histograms keep exponential buckets
    /// beside the explicit ones, for [`DatasetSnapshot::request`] to send.
    /// A series that began before its temporality was chosen counts from
    /// its next point.
    pub fn keep_exponential(&self, wanted: impl Fn(TemporalityKind) -> bool) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state
            .cumulative
            .keep_exponential(wanted(TemporalityKind::Cumulative));
        state.delta.keep_exponential(wanted(TemporalityKind::Delta));
    }

    /// Takes one interval in `temporality` at `now` (nanoseconds since the
    /// Unix epoch): a delta snapshot empties the delta series, and either
    /// one starts a new interval for the largest-value doubles.
    #[must_use]
    pub fn snapshot(&self, temporality: TemporalityKind, now: u64) -> DatasetSnapshot {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let (datasets, start) = match temporality {
            TemporalityKind::Cumulative => {
                let datasets = snapshot_of(&state.cumulative);
                state
                    .cumulative
                    .all_series()
                    .for_each(Series::reset_interval);
                (datasets, None)
            }
            TemporalityKind::Delta => {
                let taken = state.delta.take();
                let start = std::mem::replace(&mut state.delta_start, now);
                (snapshot_of(&taken), Some(start))
            }
        };
        DatasetSnapshot {
            temporality,
            datasets,
            delta_start: start,
            now,
        }
    }
}

/// One dataset's series as a snapshot keeps them.
#[derive(Debug, Clone)]
struct DatasetSeries {
    /// Schema.
    schema: Arc<TapDataset>,
    /// Series by blob values, in a stable order.
    series: BTreeMap<SeriesKey, Series>,
    /// The overflow series.
    overflow: Option<Series>,
}

/// Copies `aggregates` into snapshot form.
fn snapshot_of(aggregates: &Aggregates) -> Vec<DatasetSeries> {
    let mut out: Vec<DatasetSeries> = aggregates
        .datasets
        .values()
        .map(|dataset| DatasetSeries {
            schema: Arc::clone(&dataset.schema),
            series: dataset
                .series
                .iter()
                .map(|(key, series)| (key.clone(), series.clone()))
                .collect(),
            overflow: dataset.overflow.clone(),
        })
        .collect();
    out.sort_by(|a, b| {
        (&a.schema.plugin_id, &a.schema.plugin_key, &a.schema.dataset).cmp(&(
            &b.schema.plugin_id,
            &b.schema.plugin_key,
            &b.schema.dataset,
        ))
    });
    out
}

/// One interval of every dataset, ready to encode per destination.
#[derive(Debug, Clone)]
pub struct DatasetSnapshot {
    /// The temporality it was taken in.
    temporality: TemporalityKind,
    /// The datasets, sorted by plugin id, plugin key and name.
    datasets: Vec<DatasetSeries>,
    /// Start of a delta interval; `None` for cumulative.
    delta_start: Option<u64>,
    /// When it was taken.
    now: u64,
}

/// A string attribute.
fn string_kv(key: &str, value: &str) -> KeyValue {
    KeyValue {
        key: key.to_string(),
        value: Some(AnyValue {
            value: Some(any_value::Value::StringValue(value.to_string())),
        }),
        ..KeyValue::default()
    }
}

/// Attribute name of the blob at position `at` (from 0) of `dataset`.
fn blob_name(dataset: &TapDataset, at: usize) -> String {
    dataset
        .blobs
        .get(at)
        .cloned()
        .unwrap_or_else(|| format!("blob{}", at + 1))
}

/// Metric name suffix and unit of the double at position `at` (from 0).
fn double_name(dataset: &TapDataset, at: usize) -> (String, String) {
    dataset.doubles.get(at).map_or_else(
        || (format!("double{}", at + 1), String::new()),
        |double| (double.name.clone(), double.unit.clone()),
    )
}

impl DatasetSnapshot {
    /// Whether the snapshot holds no series.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.datasets
            .iter()
            .all(|d| d.series.is_empty() && d.overflow.is_none())
    }

    /// The snapshot as an export request at `redaction`: the reports level
    /// hides titles, paths and account ids in blob values, as diagnostics
    /// reports do, and series it makes alike merge. Histograms are sent
    /// with the buckets `histograms` names.
    ///
    /// # Returns
    ///
    /// The request, or `None` when there is nothing to send.
    #[must_use]
    pub fn request(
        &self,
        redaction: Redaction,
        histograms: HistogramKind,
    ) -> Option<ExportMetricsServiceRequest> {
        let mut scopes: Vec<ScopeMetrics> = Vec::new();
        for dataset in &self.datasets {
            let metrics = self.metrics_of(dataset, redaction, histograms);
            if metrics.is_empty() {
                continue;
            }
            let scope_name = &dataset.schema.plugin_id;
            match scopes.last_mut() {
                Some(scope) if scope.scope.as_ref().is_some_and(|s| &s.name == scope_name) => {
                    scope.metrics.extend(metrics);
                }
                _ => scopes.push(ScopeMetrics {
                    scope: Some(InstrumentationScope {
                        name: scope_name.clone(),
                        ..InstrumentationScope::default()
                    }),
                    metrics,
                    schema_url: String::new(),
                }),
            }
        }
        (!scopes.is_empty()).then(|| ExportMetricsServiceRequest {
            resource_metrics: vec![ResourceMetrics {
                resource: None,
                scope_metrics: scopes,
                schema_url: String::new(),
            }],
        })
    }

    /// One dataset's metrics at `redaction`, its histograms with the
    /// buckets `histograms` names.
    fn metrics_of(
        &self,
        dataset: &DatasetSeries,
        redaction: Redaction,
        histograms: HistogramKind,
    ) -> Vec<Metric> {
        let schema = &dataset.schema;
        // Attribute sets after redaction, merged where redaction made them
        // alike, in a stable order.
        let mut merged: BTreeMap<Vec<(String, String)>, Series> = BTreeMap::new();
        let base = vec![(PLUGIN_ATTRIBUTE.to_string(), schema.plugin_key.clone())];
        for (key, series) in &dataset.series {
            let mut attributes = base.clone();
            for (at, blob) in key.iter().enumerate() {
                let Some(value) = blob else { continue };
                let name = blob_name(schema, at);
                let value = match redaction {
                    Redaction::Secrets => value.clone(),
                    Redaction::Reports => {
                        bookclerk_config::sanitize_for_remote_upload(&name, value)
                    }
                };
                attributes.push((name, value));
            }
            merged
                .entry(attributes)
                .and_modify(|kept| kept.merge(series))
                .or_insert_with(|| series.clone());
        }
        if let Some(overflow) = &dataset.overflow {
            let mut attributes = base;
            attributes.push((OVERFLOW_ATTRIBUTE.to_string(), "true".to_string()));
            merged
                .entry(attributes)
                .and_modify(|kept| kept.merge(overflow))
                .or_insert_with(|| overflow.clone());
        }
        if merged.is_empty() {
            return Vec::new();
        }
        let temporality = match self.temporality {
            TemporalityKind::Cumulative => AggregationTemporality::Cumulative,
            TemporalityKind::Delta => AggregationTemporality::Delta,
        };
        let attrs = |attributes: &[(String, String)]| -> Vec<KeyValue> {
            attributes
                .iter()
                .map(|(key, value)| {
                    if key == OVERFLOW_ATTRIBUTE {
                        KeyValue {
                            key: key.clone(),
                            value: Some(AnyValue {
                                value: Some(any_value::Value::BoolValue(true)),
                            }),
                            ..KeyValue::default()
                        }
                    } else {
                        string_kv(key, value)
                    }
                })
                .collect()
        };
        let start_of = |series: &Series| self.delta_start.unwrap_or(series.start);
        let mut metrics = vec![Metric {
            name: format!("{}.{POINTS_METRIC}", schema.dataset),
            description: format!("Data points written to the {} dataset", schema.dataset),
            unit: "{point}".to_string(),
            data: Some(metric::Data::Sum(Sum {
                data_points: merged
                    .iter()
                    .map(|(attributes, series)| NumberDataPoint {
                        attributes: attrs(attributes),
                        start_time_unix_nano: start_of(series),
                        time_unix_nano: self.now,
                        value: Some(number_data_point::Value::AsInt(
                            i64::try_from(series.points).unwrap_or(i64::MAX),
                        )),
                        ..NumberDataPoint::default()
                    })
                    .collect(),
                aggregation_temporality: temporality as i32,
                is_monotonic: true,
            })),
            metadata: Vec::new(),
        }];
        let positions = merged
            .values()
            .map(|series| series.doubles.len())
            .max()
            .unwrap_or(0);
        for at in 0..positions {
            let (name, unit) = double_name(schema, at);
            let states = merged.iter().filter_map(|(attributes, series)| {
                series
                    .doubles
                    .get(at)
                    .and_then(Option::as_ref)
                    .filter(|state| state.has_value())
                    .map(|state| (attrs(attributes), start_of(series), state))
            });
            let data = match aggregation_of(schema, at) {
                TapAggregation::Sum => {
                    let data_points: Vec<NumberDataPoint> = states
                        .filter_map(|(attributes, start, state)| match state {
                            DoubleState::Sum(sum) => Some(NumberDataPoint {
                                attributes,
                                start_time_unix_nano: start,
                                time_unix_nano: self.now,
                                value: Some(number_data_point::Value::AsDouble(*sum)),
                                ..NumberDataPoint::default()
                            }),
                            DoubleState::Histogram { .. }
                            | DoubleState::Last { .. }
                            | DoubleState::Max(_) => None,
                        })
                        .collect();
                    (!data_points.is_empty()).then_some(metric::Data::Sum(Sum {
                        data_points,
                        aggregation_temporality: temporality as i32,
                        is_monotonic: false,
                    }))
                }
                TapAggregation::Histogram if histograms == HistogramKind::Exponential => {
                    let data_points: Vec<_> = states
                        .filter_map(|(attributes, _, state)| match state {
                            DoubleState::Histogram { exponential, .. } => exponential
                                .as_ref()?
                                .data_point(attributes, self.delta_start, self.now),
                            DoubleState::Sum(_)
                            | DoubleState::Last { .. }
                            | DoubleState::Max(_) => None,
                        })
                        .collect();
                    (!data_points.is_empty()).then_some(metric::Data::ExponentialHistogram(
                        OtlpExponential {
                            data_points,
                            aggregation_temporality: temporality as i32,
                        },
                    ))
                }
                TapAggregation::Histogram => {
                    let data_points: Vec<HistogramDataPoint> = states
                        .filter_map(|(attributes, start, state)| match state {
                            DoubleState::Histogram {
                                count,
                                sum,
                                min,
                                max,
                                buckets,
                                exponential: _,
                            } => Some(HistogramDataPoint {
                                attributes,
                                start_time_unix_nano: start,
                                time_unix_nano: self.now,
                                count: *count,
                                sum: Some(*sum),
                                bucket_counts: buckets.to_vec(),
                                explicit_bounds: HISTOGRAM_BOUNDS.to_vec(),
                                min: Some(*min),
                                max: Some(*max),
                                ..HistogramDataPoint::default()
                            }),
                            DoubleState::Sum(_)
                            | DoubleState::Last { .. }
                            | DoubleState::Max(_) => None,
                        })
                        .collect();
                    (!data_points.is_empty()).then_some(metric::Data::Histogram(Histogram {
                        data_points,
                        aggregation_temporality: temporality as i32,
                    }))
                }
                TapAggregation::LastValue | TapAggregation::Max => {
                    let data_points: Vec<NumberDataPoint> = states
                        .filter_map(|(attributes, _, state)| {
                            let value = match state {
                                DoubleState::Last { value, .. } => *value,
                                DoubleState::Max(Some(max)) => *max,
                                DoubleState::Max(None)
                                | DoubleState::Sum(_)
                                | DoubleState::Histogram { .. } => return None,
                            };
                            Some(NumberDataPoint {
                                attributes,
                                time_unix_nano: self.now,
                                value: Some(number_data_point::Value::AsDouble(value)),
                                ..NumberDataPoint::default()
                            })
                        })
                        .collect();
                    (!data_points.is_empty()).then_some(metric::Data::Gauge(Gauge { data_points }))
                }
            };
            if let Some(data) = data {
                metrics.push(Metric {
                    name: format!("{}.{name}", schema.dataset),
                    description: String::new(),
                    unit,
                    data: Some(data),
                    metadata: Vec::new(),
                });
            }
        }
        metrics
    }
}

/// Appends the scopes of `extra` to `base`'s first resource.
///
/// # Returns
///
/// The combined request; either one alone when the other is `None`.
#[must_use]
pub fn merge_requests(
    base: Option<ExportMetricsServiceRequest>,
    extra: Option<ExportMetricsServiceRequest>,
) -> Option<ExportMetricsServiceRequest> {
    match (base, extra) {
        (Some(mut base), Some(extra)) => {
            let scopes = extra
                .resource_metrics
                .into_iter()
                .flat_map(|resource| resource.scope_metrics);
            match base.resource_metrics.first_mut() {
                Some(resource) => resource.scope_metrics.extend(scopes),
                None => base.resource_metrics.push(ResourceMetrics {
                    resource: None,
                    scope_metrics: scopes.collect(),
                    schema_url: String::new(),
                }),
            }
            Some(base)
        }
        (base, extra) => base.or(extra),
    }
}

#[cfg(test)]
#[path = "datasets_tests.rs"]
mod tests;
