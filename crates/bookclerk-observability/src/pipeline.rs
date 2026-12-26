//! The pipeline from the tap to destination plugins.
//!
//! The tap hands each log and finished span to [`Pipeline`], which samples
//! and filters it against the current [`Plan`] and copies it, at each
//! destination's redaction level, into a bounded in-memory lane per
//! destination and signal. One task per lane cuts batches to the plugin's
//! declared limits, encodes them once and sends them in order, one in
//! flight at a time. Nothing is written to the database: sending is best
//! effort with no backlog, and a lane that fills drops its oldest records
//! and reports how many in its next batch.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use bookclerk_config::telemetry_tap::{send_span, TapDataPoint, TapDataset, TapLog, TelemetrySink};
use bookclerk_plugin_abi::observability::{outcome_after_reply, BatchDecision};
use bookclerk_plugin_abi::{
    MetricsTemporality, ObservabilityBatch, ObservabilityEncoding, ObservabilityOutcome,
    ObservabilitySignal, PluginError, OBSERVABILITY_CALL_DEADLINE_MS,
};
use bookclerk_plugin_manifest::{
    HistogramKind, ObservabilityEncodingKind, ObservabilitySignalKind, TemporalityKind,
};
use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::Span;
use opentelemetry_sdk::trace::SpanData;
use tokio::sync::Notify;
use tokio::time::Instant;
use tracing::{Instrument as _, Level};

use crate::datasets::{merge_requests, DatasetMetrics, DatasetSnapshot};
use crate::encode::{self, encode, log_size, record_size, resource};
use crate::metrics::{data_points, BuiltInMetrics};
use crate::plan::{DestinationKey, DestinationPlan, Plan};
use crate::record::{self, ScopedLog};
use crate::sampling::keep;
use crate::settings::Redaction;
use crate::tail::{tail_item, TailCollector};

/// Bytes a lane holds before it drops its oldest records: 8 MiB.
pub const LANE_BUFFER_BYTES: usize = 8 * 1024 * 1024;

/// Longest a batch for a sleeping destination is held before it is sent
/// anyway, waking the plugin.
pub const HOLD_WHILE_ASLEEP: Duration = Duration::from_secs(60);

/// Most sends of one batch.
pub const MAX_ATTEMPTS: u32 = 5;

/// Oldest a batch's records may be for it to be sent again.
pub const MAX_RETRY_AGE: Duration = Duration::from_secs(15 * 60);

/// Longest the pipeline waits for one send, waking the plugin included:
/// twice the ABI's call deadline, which the plugin host enforces on the
/// handler call itself.
pub const SEND_GUARD: Duration = Duration::from_millis(2 * OBSERVABILITY_CALL_DEADLINE_MS as u64);

/// Longest shutdown waits for lanes to empty.
pub const SHUTDOWN_FLUSH: Duration = Duration::from_secs(5);

/// Bytes kept free in a batch for the resource and scope envelope.
const ENVELOPE_BYTES: usize = 4096;

/// Where batches go: the daemon's bridge to destination plugin instances.
#[async_trait]
pub trait Sender: Send + Sync + 'static {
    /// Calls the instance's handler for `batch.signal` and returns its
    /// answer, or the error of the call.
    async fn send(
        &self,
        destination: &DestinationKey,
        batch: ObservabilityBatch,
    ) -> Result<ObservabilityOutcome, PluginError>;

    /// Whether the instance's plugin is running now. A sleeping one gets
    /// batches only when they are full or [`HOLD_WHILE_ASLEEP`] old.
    fn is_awake(&self, destination: &DestinationKey) -> bool;
}

/// One record waiting in a lane.
#[derive(Debug)]
enum Item {
    /// A log record.
    Log(ScopedLog),
    /// A span.
    Span(Span),
    /// One collection interval of metrics.
    Metrics(ExportMetricsServiceRequest),
    /// One custom data point as written, for a local store.
    DataPoint(ScopedLog),
    /// One tail item, already encoded as JSON.
    Tail(Vec<u8>),
}

/// An [`Item`] with its size and times.
#[derive(Debug)]
struct Queued {
    /// The record.
    item: Item,
    /// Bytes it adds to a batch in the lane's encoding.
    bytes: usize,
    /// Records it counts as (data points for metrics).
    records: u32,
    /// Its time, in nanoseconds since the Unix epoch.
    time_unix_nano: u64,
    /// When it was queued.
    at: Instant,
}

/// How a lane batches and encodes.
#[derive(Debug, Clone)]
struct LaneConfig {
    /// The destination's name, for logs and the dropped metric.
    name: String,
    /// Encoding of batch bodies.
    encoding: ObservabilityEncodingKind,
    /// Temporality of metrics batches.
    temporality: TemporalityKind,
    /// Buckets of the histograms in metrics batches.
    histograms: HistogramKind,
    /// Largest batch body.
    max_batch_bytes: usize,
    /// Most records in a batch.
    max_batch_records: u32,
    /// Largest record.
    max_record_bytes: usize,
    /// Longest a record waits while the plugin is awake.
    flush_interval: Duration,
    /// The destination's redaction level.
    redaction: Redaction,
    /// The OTel resource it receives.
    resource: Resource,
}

impl LaneConfig {
    /// The lane configuration for `destination`.
    fn new(destination: &DestinationPlan, plan: &Plan) -> Self {
        let manifest = &destination.manifest;
        Self {
            name: destination.name.clone(),
            encoding: manifest.encoding,
            temporality: destination.metrics.unwrap_or(manifest.temporality),
            histograms: manifest.histograms,
            max_batch_bytes: usize::try_from(manifest.max_batch_bytes).unwrap_or(usize::MAX),
            max_batch_records: manifest.max_batch_records.max(1),
            max_record_bytes: usize::try_from(manifest.max_record_bytes).unwrap_or(usize::MAX),
            flush_interval: Duration::from_secs(u64::from(manifest.flush_interval.max(1))),
            redaction: destination.options.redaction,
            resource: resource(&plan.resource, &destination.options),
        }
    }
}

/// What a lane holds.
#[derive(Debug, Default)]
struct LaneState {
    /// Records in arrival order.
    items: VecDeque<Queued>,
    /// Sum of their sizes.
    bytes: usize,
    /// Records lost since the last batch that went out, for its
    /// `dropped_records`.
    unreported: u64,
    /// Records lost to the buffer (full, or a record too large) not yet
    /// counted in the dropped metric.
    unmetered: u64,
    /// Set when the lane is retired: send what is left, then stop.
    closed: bool,
    /// Whether a batch is being sent.
    sending: bool,
}

impl LaneState {
    /// Counts records the buffer lost: reported on the next batch and
    /// metered when that batch is taken.
    fn overflowed(&mut self, records: u64) {
        self.unreported = self.unreported.saturating_add(records);
        self.unmetered = self.unmetered.saturating_add(records);
    }
}

/// What [`Lane::take`] hands the sending task.
#[derive(Debug)]
struct Taken {
    /// The batch's records.
    items: Vec<Queued>,
    /// Records lost since the last batch went out, for `dropped_records`.
    unreported: u64,
    /// Buffer losses to add to the dropped metric now.
    unmetered: u64,
}

/// One destination's buffer for one signal, and its sending task.
#[derive(Debug)]
struct Lane {
    /// The destination.
    key: DestinationKey,
    /// The signal.
    signal: ObservabilitySignalKind,
    /// How it batches; replaced when the plan changes.
    config: RwLock<LaneConfig>,
    /// What it holds.
    state: Mutex<LaneState>,
    /// Wakes the sending task.
    wake: Notify,
    /// Wakes shutdown when the lane empties.
    drained: Notify,
}

impl Lane {
    /// This lane's configuration.
    fn config(&self) -> LaneConfig {
        self.config
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Queues one record, dropping the oldest ones past the buffer cap.
    fn push(&self, item: Item, bytes: usize, records: u32, time_unix_nano: u64) {
        let (max_record, max_batch, max_records) = {
            let config = self.config.read().unwrap_or_else(PoisonError::into_inner);
            (
                config.max_record_bytes,
                config.max_batch_bytes,
                config.max_batch_records,
            )
        };
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.closed {
            return;
        }
        if bytes > max_record && !matches!(item, Item::Metrics(_)) {
            state.overflowed(u64::from(records));
            drop(state);
            // The lane task meters the loss now, batch or not.
            self.wake.notify_one();
            return;
        }
        let was_empty = state.items.is_empty();
        state.items.push_back(Queued {
            item,
            bytes,
            records,
            time_unix_nano,
            at: Instant::now(),
        });
        state.bytes = state.bytes.saturating_add(bytes);
        while state.bytes > LANE_BUFFER_BYTES && state.items.len() > 1 {
            if let Some(old) = state.items.pop_front() {
                state.bytes = state.bytes.saturating_sub(old.bytes);
                state.overflowed(u64::from(old.records));
            }
        }
        let full = state.bytes.saturating_add(ENVELOPE_BYTES) >= max_batch
            || u32::try_from(state.items.len()).unwrap_or(u32::MAX) >= max_records;
        drop(state);
        if was_empty || full || self.signal == ObservabilitySignalKind::Metrics {
            self.wake.notify_one();
        }
    }

    /// Takes the next batch's records from the front of the lane, with the
    /// losses not yet reported to the plugin and those not yet metered.
    fn take(&self, config: &LaneConfig) -> Taken {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let budget = config.max_batch_bytes.saturating_sub(ENVELOPE_BYTES);
        let mut taken = Vec::new();
        let mut bytes = 0usize;
        let mut records = 0u32;
        while let Some(next) = state.items.front() {
            let first = taken.is_empty();
            if !first
                && (matches!(next.item, Item::Metrics(_))
                    || bytes.saturating_add(next.bytes) > budget
                    || records.saturating_add(next.records) > config.max_batch_records)
            {
                break;
            }
            let Some(next) = state.items.pop_front() else {
                break;
            };
            bytes = bytes.saturating_add(next.bytes);
            records = records.saturating_add(next.records);
            state.bytes = state.bytes.saturating_sub(next.bytes);
            let metrics = matches!(next.item, Item::Metrics(_));
            taken.push(next);
            if metrics {
                break;
            }
        }
        state.sending = !taken.is_empty();
        Taken {
            unreported: std::mem::take(&mut state.unreported),
            unmetered: std::mem::take(&mut state.unmetered),
            items: taken,
        }
    }

    /// Puts records that did not fit back at the front, in order.
    fn put_back(&self, items: Vec<Queued>) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        for item in items.into_iter().rev() {
            state.bytes = state.bytes.saturating_add(item.bytes);
            state.items.push_front(item);
        }
    }

    /// Counts `records` refused before they were queued (over the record
    /// limit): metered with the next batch and reported to the plugin in it.
    fn refuse(&self, records: u64) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.overflowed(records);
        drop(state);
        self.wake.notify_one();
    }

    /// Counts `records` as lost and not yet reported to the plugin (they
    /// were already metered).
    fn lost(&self, records: u64) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.unreported = state.unreported.saturating_add(records);
    }

    /// Marks the in-flight batch finished and wakes shutdown if empty.
    fn sent(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.sending = false;
        let empty = state.items.is_empty();
        drop(state);
        if empty {
            self.drained.notify_waiters();
        }
    }

    /// Whether nothing is queued or in flight.
    fn is_idle(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.items.is_empty() && !state.sending
    }

    /// Retires the lane: what is queued is still sent, then its task ends.
    fn close(&self) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .closed = true;
        self.wake.notify_one();
    }
}

/// The ABI spelling of a signal.
fn abi_signal(signal: ObservabilitySignalKind) -> ObservabilitySignal {
    match signal {
        ObservabilitySignalKind::Logs => ObservabilitySignal::Logs,
        ObservabilitySignalKind::Traces => ObservabilitySignal::Traces,
        ObservabilitySignalKind::Metrics => ObservabilitySignal::Metrics,
        ObservabilitySignalKind::DataPoints => ObservabilitySignal::DataPoints,
        ObservabilitySignalKind::Tail => ObservabilitySignal::Tail,
    }
}

/// The ABI spelling of an encoding.
fn abi_encoding(encoding: ObservabilityEncodingKind) -> ObservabilityEncoding {
    match encoding {
        ObservabilityEncodingKind::OtlpJson => ObservabilityEncoding::OtlpJson,
        ObservabilityEncodingKind::OtlpProtobuf => ObservabilityEncoding::OtlpProtobuf,
        ObservabilityEncodingKind::Records => ObservabilityEncoding::Records,
    }
}

/// The ABI spelling of a temporality.
fn abi_temporality(temporality: TemporalityKind) -> MetricsTemporality {
    match temporality {
        TemporalityKind::Cumulative => MetricsTemporality::Cumulative,
        TemporalityKind::Delta => MetricsTemporality::Delta,
    }
}

/// Shared state behind [`Pipeline`].
struct Inner {
    /// The plan in effect.
    plan: RwLock<Arc<Plan>>,
    /// Lanes by destination and signal.
    lanes: Mutex<HashMap<(DestinationKey, ObservabilitySignalKind), Arc<Lane>>>,
    /// Where batches go.
    sender: Arc<dyn Sender>,
    /// Built-in metrics.
    metrics: BuiltInMetrics,
    /// Custom metrics from plugins' datasets.
    datasets: DatasetMetrics,
    /// Logs held until their unit of work ends, for tail consumers.
    tail: TailCollector,
    /// Wakes the metrics collector when the plan changes.
    metrics_wake: Notify,
    /// Set by [`Pipeline::shutdown`].
    stopping: AtomicBool,
}

/// The host's observability pipeline. Install it as the tap's sink with
/// [`bookclerk_config::telemetry_tap::install_sink`].
#[derive(Clone)]
pub struct Pipeline {
    /// Shared state.
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Pipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pipeline").finish_non_exhaustive()
    }
}

impl Pipeline {
    /// A pipeline that sends nothing until [`Self::apply`] gives it a plan,
    /// with its metrics collector started. Call inside a Tokio runtime.
    #[must_use]
    pub fn start(sender: Arc<dyn Sender>, resource: encode::ResourceBase) -> Self {
        let pipeline = Self {
            inner: Arc::new(Inner {
                plan: RwLock::new(Arc::new(Plan::off(resource))),
                lanes: Mutex::new(HashMap::new()),
                sender,
                metrics: BuiltInMetrics::new(),
                datasets: DatasetMetrics::default(),
                tail: TailCollector::default(),
                metrics_wake: Notify::new(),
                stopping: AtomicBool::new(false),
            }),
        };
        let collector = pipeline.clone();
        bookclerk_config::task::spawn_service("observability.metrics", async move {
            collector.collect_metrics().await;
        });
        pipeline
    }

    /// The plan in effect.
    #[must_use]
    pub fn plan(&self) -> Arc<Plan> {
        self.inner
            .plan
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Puts `plan` in effect: lanes for destinations it no longer names are
    /// retired (what they hold is still sent), new ones are started and
    /// kept ones take its limits.
    pub fn apply(&self, plan: Plan) {
        let plan = Arc::new(plan);
        let mut wanted = Vec::new();
        for destination in &plan.destinations {
            for (signal, on) in [
                (ObservabilitySignalKind::Logs, destination.logs),
                (ObservabilitySignalKind::Traces, destination.traces),
                (
                    ObservabilitySignalKind::Metrics,
                    destination.metrics.is_some(),
                ),
                (ObservabilitySignalKind::DataPoints, destination.data_points),
                (ObservabilitySignalKind::Tail, destination.tail),
            ] {
                if on {
                    wanted.push((
                        (destination.key.clone(), signal),
                        LaneConfig::new(destination, &plan),
                    ));
                }
            }
        }
        {
            let mut lanes = self
                .inner
                .lanes
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            lanes.retain(|key, lane| {
                let keep = wanted.iter().any(|(k, _)| k == key);
                if !keep {
                    lane.close();
                }
                keep
            });
            for (key, config) in wanted {
                if let Some(lane) = lanes.get(&key) {
                    *lane.config.write().unwrap_or_else(PoisonError::into_inner) = config;
                    continue;
                }
                let lane = Arc::new(Lane {
                    key: key.0.clone(),
                    signal: key.1,
                    config: RwLock::new(config),
                    state: Mutex::new(LaneState::default()),
                    wake: Notify::new(),
                    drained: Notify::new(),
                });
                lanes.insert(key, lane.clone());
                let pipeline = self.clone();
                bookclerk_config::task::spawn_service("observability.lane", async move {
                    pipeline.run_lane(lane).await;
                });
            }
        }
        if !plan.sends_tail() {
            // Nothing will take what is held.
            self.inner.tail.clear();
        }
        let exponential: Vec<TemporalityKind> = plan
            .destinations
            .iter()
            .filter(|d| d.manifest.histograms == HistogramKind::Exponential)
            .filter_map(|d| d.metrics)
            .collect();
        if !exponential.is_empty() {
            self.inner.metrics.keep_exponential();
        }
        self.inner
            .datasets
            .keep_exponential(|temporality| exponential.contains(&temporality));
        *self
            .inner
            .plan
            .write()
            .unwrap_or_else(PoisonError::into_inner) = plan;
        self.inner.metrics_wake.notify_one();
    }

    /// Sends what the lanes hold for at most [`SHUTDOWN_FLUSH`], then stops
    /// accepting records.
    pub async fn shutdown(&self) {
        self.inner.stopping.store(true, Ordering::Relaxed);
        let lanes: Vec<Arc<Lane>> = self
            .inner
            .lanes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .cloned()
            .collect();
        for lane in &lanes {
            lane.close();
        }
        let deadline = Instant::now() + SHUTDOWN_FLUSH;
        for lane in lanes {
            loop {
                // Register before checking, so a lane that empties in
                // between still wakes this wait.
                let drained = lane.drained.notified();
                tokio::pin!(drained);
                drained.as_mut().enable();
                if lane.is_idle() {
                    break;
                }
                if tokio::time::timeout_at(deadline, drained).await.is_err() {
                    return;
                }
            }
        }
    }

    /// The lanes for `signal`.
    fn lanes_for(&self, signal: ObservabilitySignalKind) -> Vec<Arc<Lane>> {
        self.inner
            .lanes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|((_, s), _)| *s == signal)
            .map(|(_, lane)| lane.clone())
            .collect()
    }

    /// Queues one log record into every logs lane.
    fn queue_log(&self, build: impl Fn(Redaction) -> ScopedLog) {
        for lane in self.lanes_for(ObservabilitySignalKind::Logs) {
            let config = lane.config();
            let log = build(config.redaction);
            let bytes = log_size(&log, config.encoding);
            let time = log.record.time_unix_nano;
            lane.push(Item::Log(log), bytes, 1, time);
        }
    }

    /// Collects metrics every interval for each metrics lane.
    async fn collect_metrics(&self) {
        loop {
            let interval = self.plan().metrics_interval;
            let Some(interval) = interval else {
                self.inner.metrics_wake.notified().await;
                continue;
            };
            let period = Duration::from_secs(u64::from(interval));
            tokio::select! {
                () = tokio::time::sleep(period) => {}
                () = self.inner.metrics_wake.notified() => continue,
            }
            if self.inner.stopping.load(Ordering::Relaxed) {
                return;
            }
            let lanes = self.lanes_for(ObservabilitySignalKind::Metrics);
            // The built-in delta metrics are taken with both kinds of
            // histogram every interval, wanted or not, so a destination that
            // changes its kind gets no observation twice.
            let mut collected: HashMap<
                (TemporalityKind, HistogramKind),
                Option<ExportMetricsServiceRequest>,
            > = [HistogramKind::Explicit, HistogramKind::Exponential]
                .into_iter()
                .map(|histograms| {
                    let temporality = TemporalityKind::Delta;
                    let request = self.inner.metrics.collect(temporality, histograms);
                    ((temporality, histograms), request)
                })
                .collect();
            // Both temporalities are taken every interval, wanted or not,
            // so the delta series start afresh and the largest-value
            // doubles cover one interval.
            let now = record::nanos(std::time::SystemTime::now());
            let snapshots: HashMap<TemporalityKind, DatasetSnapshot> =
                [TemporalityKind::Cumulative, TemporalityKind::Delta]
                    .into_iter()
                    .map(|temporality| {
                        (temporality, self.inner.datasets.snapshot(temporality, now))
                    })
                    .collect();
            let dataset_metrics = self.plan().dataset_metrics;
            // Collected either way, so a delta collection starts afresh
            // when the built-in metrics are turned back on; sent only when
            // they are on (datasets alone also open metrics lanes).
            let built_in_metrics = self.plan().built_in_metrics;
            for lane in lanes {
                let config = lane.config();
                let built_in = collected
                    .entry((config.temporality, config.histograms))
                    .or_insert_with(|| {
                        self.inner
                            .metrics
                            .collect(config.temporality, config.histograms)
                    })
                    .clone()
                    .filter(|_| built_in_metrics);
                let datasets = snapshots
                    .get(&config.temporality)
                    .filter(|_| dataset_metrics)
                    .and_then(|snapshot| snapshot.request(config.redaction, config.histograms));
                let Some(request) = merge_requests(built_in, datasets) else {
                    continue;
                };
                let mut request = encode::metrics_request(config.resource.clone(), request);
                let oversized =
                    drop_oversized_points(&mut request, config.max_record_bytes, config.encoding);
                if oversized > 0 {
                    lane.refuse(oversized);
                }
                if data_points(&request) == 0 {
                    continue;
                }
                let records = u32::try_from(data_points(&request)).unwrap_or(u32::MAX);
                let bytes = record_size(&request, config.encoding);
                lane.push(
                    Item::Metrics(request),
                    bytes,
                    records,
                    record::nanos(std::time::SystemTime::now()),
                );
            }
        }
    }

    /// Sends a lane's batches until it is retired and empty.
    async fn run_lane(&self, lane: Arc<Lane>) {
        loop {
            let config = lane.config();
            let ready = {
                let mut state = lane.state.lock().unwrap_or_else(PoisonError::into_inner);
                if state.items.is_empty() {
                    // Records refused with nothing queued are metered now;
                    // the plugin still hears of them in its next batch.
                    let unmetered = std::mem::take(&mut state.unmetered);
                    let closed = state.closed;
                    drop(state);
                    if unmetered > 0 {
                        self.inner.metrics.record_dropped(
                            &config.name,
                            lane.signal.as_str(),
                            unmetered,
                        );
                    }
                    if closed {
                        lane.drained.notify_waiters();
                        return;
                    }
                    None
                } else {
                    let awake = self.inner.sender.is_awake(&lane.key);
                    // A metrics collection already waited out its interval,
                    // so it goes at once to a running plugin; a sleeping
                    // one is held like any other batch.
                    let full = state.bytes.saturating_add(ENVELOPE_BYTES) >= config.max_batch_bytes
                        || u32::try_from(state.items.len()).unwrap_or(u32::MAX)
                            >= config.max_batch_records
                        || (awake
                            && state
                                .items
                                .iter()
                                .any(|q| matches!(q.item, Item::Metrics(_))));
                    let hold = if awake {
                        config.flush_interval
                    } else {
                        config.flush_interval.max(HOLD_WHILE_ASLEEP)
                    };
                    let oldest = state.items.front().map_or_else(Instant::now, |q| q.at);
                    Some((full || state.closed, oldest + hold))
                }
            };
            match ready {
                None => lane.wake.notified().await,
                Some((false, at)) if Instant::now() < at => {
                    tokio::select! {
                        () = lane.wake.notified() => {}
                        () = tokio::time::sleep_until(at) => {}
                    }
                }
                Some(_) => {
                    self.send_next(&lane, &config).await;
                    lane.sent();
                }
            }
        }
    }

    /// Cuts, encodes and sends the lane's next batch.
    async fn send_next(&self, lane: &Lane, config: &LaneConfig) {
        let Taken {
            mut items,
            unreported: dropped,
            unmetered,
        } = lane.take(config);
        if unmetered > 0 {
            self.inner
                .metrics
                .record_dropped(&config.name, lane.signal.as_str(), unmetered);
        }
        let body = loop {
            if items.is_empty() {
                // Nothing goes out now: the next batch reports the losses.
                lane.lost(dropped);
                return;
            }
            // A metrics collection is queued whole, so it alone can hold
            // more data points than a batch may carry.
            let too_many = items.iter().map(|q| u64::from(q.records)).sum::<u64>()
                > u64::from(config.max_batch_records);
            match self.body(lane.signal, config, &items) {
                Ok(body) if body.len() <= config.max_batch_bytes && !too_many => break body,
                Ok(_) if items.len() > 1 => {
                    let rest = items.split_off(items.len() / 2);
                    lane.put_back(rest);
                }
                Ok(_) | Err(_) => {
                    let records: u64 = items.iter().map(|q| u64::from(q.records)).sum();
                    // The pieces keep the collection's time and queue age.
                    let (split, time_unix_nano, at) = match items.pop() {
                        Some(Queued {
                            item: Item::Metrics(request),
                            time_unix_nano,
                            at,
                            ..
                        }) => (split_metrics(request), time_unix_nano, at),
                        Some(Queued {
                            item: Item::Log(_) | Item::Span(_) | Item::DataPoint(_) | Item::Tail(_),
                            ..
                        })
                        | None => (Vec::new(), 0, Instant::now()),
                    };
                    if split.len() > 1 {
                        let pieces = split
                            .into_iter()
                            .map(|request| Queued {
                                records: u32::try_from(data_points(&request)).unwrap_or(u32::MAX),
                                bytes: record_size(&request, config.encoding),
                                item: Item::Metrics(request),
                                time_unix_nano,
                                at,
                            })
                            .collect();
                        lane.put_back(pieces);
                    } else {
                        self.inner.metrics.record_dropped(
                            &config.name,
                            lane.signal.as_str(),
                            records,
                        );
                        lane.lost(records);
                    }
                    // Nothing goes out now: the next batch reports the losses.
                    lane.lost(dropped);
                    return;
                }
            }
        };
        let record_count: u32 = items.iter().map(|q| q.records).sum();
        let first = items.iter().map(|q| q.time_unix_nano).min().unwrap_or(0);
        let last = items.iter().map(|q| q.time_unix_nano).max().unwrap_or(0);
        let queued_at = items
            .iter()
            .map(|q| q.at)
            .min()
            .unwrap_or_else(Instant::now);
        drop(items);
        let mut attempt = 1u32;
        loop {
            let batch = ObservabilityBatch {
                signal: abi_signal(lane.signal),
                // A tail body is JSON whatever the plugin's encoding.
                encoding: if lane.signal == ObservabilitySignalKind::Tail {
                    ObservabilityEncoding::Records
                } else {
                    abi_encoding(config.encoding)
                },
                body: body.clone(),
                record_count,
                attempt,
                dropped_records: (dropped > 0).then_some(dropped),
                temporality: abi_temporality(config.temporality),
                first_time_unix_nano: first,
                last_time_unix_nano: last,
            };
            let span = send_span();
            // The plugin host cuts the handler call itself at the ABI's
            // deadline. This guard only catches a sender that never answers,
            // so it leaves room for waking a sleeping plugin first: firing at
            // the call deadline would resend a batch whose first copy may
            // still arrive.
            let deadline = SEND_GUARD;
            let reply = tokio::time::timeout(deadline, self.inner.sender.send(&lane.key, batch))
                .instrument(span.clone())
                .await
                .unwrap_or_else(|_| {
                    Err(PluginError::deadline_exceeded(format!(
                        "the {} handler took longer than {} s",
                        lane.signal.as_str(),
                        deadline.as_secs()
                    )))
                });
            match outcome_after_reply(&reply, record_count) {
                BatchDecision::Delivered => return,
                BatchDecision::Partial { rejected, message } => {
                    // The accepted part is delivered; the rejected records
                    // are lost for good, so they count as dropped.
                    lane.lost(rejected);
                    self.inner
                        .metrics
                        .record_dropped(&config.name, lane.signal.as_str(), rejected);
                    span.in_scope(|| {
                        tracing::warn!(
                            destination = %config.name,
                            signal = lane.signal.as_str(),
                            rejected,
                            reason = %message,
                            "observability destination refused some records"
                        );
                    });
                    return;
                }
                // A retry whose wait would carry the batch past its age
                // limit is not waited for: the batch is dropped now.
                BatchDecision::Retry { after, message }
                    if attempt < MAX_ATTEMPTS
                        && queued_at.elapsed() + after.unwrap_or_else(|| backoff(attempt))
                            < MAX_RETRY_AGE
                        && !lane
                            .state
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .closed =>
                {
                    let wait = after.unwrap_or_else(|| backoff(attempt));
                    span.in_scope(|| {
                        tracing::debug!(
                            destination = %config.name,
                            signal = lane.signal.as_str(),
                            attempt,
                            wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
                            reason = %message,
                            "observability batch will be sent again"
                        );
                    });
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                }
                BatchDecision::Retry { message, .. } | BatchDecision::Failed { message } => {
                    lane.lost(u64::from(record_count));
                    self.inner.metrics.record_dropped(
                        &config.name,
                        lane.signal.as_str(),
                        u64::from(record_count),
                    );
                    span.in_scope(|| {
                        tracing::warn!(
                            destination = %config.name,
                            signal = lane.signal.as_str(),
                            records = record_count,
                            attempts = attempt,
                            reason = %message,
                            "observability batch dropped"
                        );
                    });
                    return;
                }
            }
        }
    }

    /// The encoded body of a batch of `items`.
    fn body(
        &self,
        signal: ObservabilitySignalKind,
        config: &LaneConfig,
        items: &[Queued],
    ) -> Result<Vec<u8>, String> {
        match signal {
            ObservabilitySignalKind::Logs => {
                let logs = items
                    .iter()
                    .filter_map(|q| match &q.item {
                        Item::Log(log) => Some(log.clone()),
                        Item::Span(_) | Item::Metrics(_) | Item::DataPoint(_) | Item::Tail(_) => {
                            None
                        }
                    })
                    .collect();
                encode::logs_body(config.resource.clone(), logs, config.encoding)
            }
            ObservabilitySignalKind::DataPoints => {
                let points = items
                    .iter()
                    .filter_map(|q| match &q.item {
                        Item::DataPoint(point) => Some(point.clone()),
                        Item::Log(_) | Item::Span(_) | Item::Metrics(_) | Item::Tail(_) => None,
                    })
                    .collect();
                encode(
                    &encode::logs_request(config.resource.clone(), points),
                    config.encoding,
                )
            }
            ObservabilitySignalKind::Traces => {
                let spans = items
                    .iter()
                    .filter_map(|q| match &q.item {
                        Item::Span(span) => Some(span.clone()),
                        Item::Log(_) | Item::Metrics(_) | Item::DataPoint(_) | Item::Tail(_) => {
                            None
                        }
                    })
                    .collect();
                encode(
                    &encode::traces_request(config.resource.clone(), spans),
                    config.encoding,
                )
            }
            ObservabilitySignalKind::Metrics => match items.first().map(|q| &q.item) {
                Some(Item::Metrics(request)) => encode(request, config.encoding),
                Some(Item::Log(_) | Item::Span(_) | Item::DataPoint(_) | Item::Tail(_)) | None => {
                    Err("no metrics in the batch".into())
                }
            },
            ObservabilitySignalKind::Tail => {
                // A JSON array of the items, whatever the encoding.
                let mut body = Vec::with_capacity(items.iter().map(|q| q.bytes).sum::<usize>() + 2);
                body.push(b'[');
                for (index, item) in items
                    .iter()
                    .filter_map(|q| match &q.item {
                        Item::Tail(json) => Some(json),
                        Item::Log(_) | Item::Span(_) | Item::Metrics(_) | Item::DataPoint(_) => {
                            None
                        }
                    })
                    .enumerate()
                {
                    if index > 0 {
                        body.push(b',');
                    }
                    body.extend_from_slice(item);
                }
                body.push(b']');
                Ok(body)
            }
        }
    }
}

/// Wait before resending after `attempt` sends, when the destination did
/// not say: 1 s, doubling, at most 1 min.
fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(1u64 << attempt.saturating_sub(1).min(6)).min(Duration::from_secs(60))
}

/// Removes each data point larger than `max_record` bytes in `encoding`,
/// and each metric that holds no data point, as a log record over the plugin's record
/// limit is dropped.
///
/// # Arguments
///
/// * `request` - the collection, edited in place.
/// * `max_record` - the plugin's `max_record_bytes`.
/// * `encoding` - the encoding the plugin receives, which sizes a point.
///
/// # Returns
///
/// How many data points were removed.
fn drop_oversized_points(
    request: &mut ExportMetricsServiceRequest,
    max_record: usize,
    encoding: ObservabilityEncodingKind,
) -> u64 {
    use opentelemetry_proto::tonic::metrics::v1::metric::Data;
    let mut dropped = 0u64;
    let mut fits = |size: usize| {
        let fits = size <= max_record;
        if !fits {
            dropped = dropped.saturating_add(1);
        }
        fits
    };
    for scope in request
        .resource_metrics
        .iter_mut()
        .flat_map(|r| &mut r.scope_metrics)
    {
        for metric in &mut scope.metrics {
            match &mut metric.data {
                Some(Data::Gauge(d)) => d.data_points.retain(|p| fits(record_size(p, encoding))),
                Some(Data::Sum(d)) => d.data_points.retain(|p| fits(record_size(p, encoding))),
                Some(Data::Histogram(d)) => {
                    d.data_points.retain(|p| fits(record_size(p, encoding)));
                }
                Some(Data::ExponentialHistogram(d)) => {
                    d.data_points.retain(|p| fits(record_size(p, encoding)));
                }
                Some(Data::Summary(d)) => d.data_points.retain(|p| fits(record_size(p, encoding))),
                None => {}
            }
        }
        scope.metrics.retain(|metric| match &metric.data {
            Some(Data::Gauge(d)) => !d.data_points.is_empty(),
            Some(Data::Sum(d)) => !d.data_points.is_empty(),
            Some(Data::Histogram(d)) => !d.data_points.is_empty(),
            Some(Data::ExponentialHistogram(d)) => !d.data_points.is_empty(),
            Some(Data::Summary(d)) => !d.data_points.is_empty(),
            None => false,
        });
    }
    dropped
}

/// Halves a metrics request by metric, so each piece fits a batch; a
/// request with a single metric is halved by data point instead. Returns
/// one piece when it holds a single data point.
fn split_metrics(request: ExportMetricsServiceRequest) -> Vec<ExportMetricsServiceRequest> {
    use opentelemetry_proto::tonic::metrics::v1::{ResourceMetrics, ScopeMetrics};
    let total: usize = request
        .resource_metrics
        .iter()
        .flat_map(|r| &r.scope_metrics)
        .map(|s| s.metrics.len())
        .sum();
    if total < 2 {
        return split_points(request);
    }
    let half = total / 2;
    let mut first = ExportMetricsServiceRequest::default();
    let mut second = ExportMetricsServiceRequest::default();
    let mut seen = 0usize;
    for resource in request.resource_metrics {
        let mut parts = [Vec::new(), Vec::new()];
        for scope in resource.scope_metrics {
            let mut halves: [Vec<_>; 2] = [Vec::new(), Vec::new()];
            for metric in scope.metrics {
                halves[usize::from(seen >= half)].push(metric);
                seen += 1;
            }
            for (part, metrics) in parts.iter_mut().zip(halves) {
                if !metrics.is_empty() {
                    part.push(ScopeMetrics {
                        scope: scope.scope.clone(),
                        metrics,
                        schema_url: scope.schema_url.clone(),
                    });
                }
            }
        }
        for (out, scope_metrics) in [&mut first, &mut second].into_iter().zip(parts) {
            if !scope_metrics.is_empty() {
                out.resource_metrics.push(ResourceMetrics {
                    resource: resource.resource.clone(),
                    scope_metrics,
                    schema_url: resource.schema_url.clone(),
                });
            }
        }
    }
    vec![first, second]
}

/// Halves the data points of a request that holds one metric. Returns the
/// request whole when it holds no metric or a single data point.
fn split_points(mut request: ExportMetricsServiceRequest) -> Vec<ExportMetricsServiceRequest> {
    use opentelemetry_proto::tonic::metrics::v1::metric::Data;
    /// Moves the back half of `points` into a new vector.
    fn back_half<T>(points: &mut Vec<T>) -> Vec<T> {
        let half = points.len() / 2;
        points.split_off(half)
    }
    let Some(metric) = request
        .resource_metrics
        .iter_mut()
        .flat_map(|r| &mut r.scope_metrics)
        .flat_map(|s| &mut s.metrics)
        .next()
    else {
        return vec![request];
    };
    let mut second = metric.clone();
    let moved = match (&mut metric.data, &mut second.data) {
        (Some(Data::Gauge(a)), Some(Data::Gauge(b))) if a.data_points.len() > 1 => {
            b.data_points = back_half(&mut a.data_points);
            true
        }
        (Some(Data::Sum(a)), Some(Data::Sum(b))) if a.data_points.len() > 1 => {
            b.data_points = back_half(&mut a.data_points);
            true
        }
        (Some(Data::Histogram(a)), Some(Data::Histogram(b))) if a.data_points.len() > 1 => {
            b.data_points = back_half(&mut a.data_points);
            true
        }
        (Some(Data::ExponentialHistogram(a)), Some(Data::ExponentialHistogram(b)))
            if a.data_points.len() > 1 =>
        {
            b.data_points = back_half(&mut a.data_points);
            true
        }
        (Some(Data::Summary(a)), Some(Data::Summary(b))) if a.data_points.len() > 1 => {
            b.data_points = back_half(&mut a.data_points);
            true
        }
        _ => false,
    };
    if !moved {
        return vec![request];
    }
    let mut other = request.clone();
    if let Some(slot) = other
        .resource_metrics
        .iter_mut()
        .flat_map(|r| &mut r.scope_metrics)
        .flat_map(|s| &mut s.metrics)
        .next()
    {
        *slot = second;
    }
    vec![request, other]
}

impl TelemetrySink for Pipeline {
    fn wants_log(&self, level: &Level, target: &str) -> bool {
        let plan = self.plan();
        (plan.sends_logs() || plan.sends_tail()) && plan.admits(*level, target)
    }

    fn log(&self, log: TapLog) {
        let plan = self.plan();
        // Tail consumers see every unit of work: no head sampling.
        if plan.sends_tail() {
            self.inner.tail.log(&log);
        }
        if !plan.sends_logs() || !keep(log.trace_id.as_ref(), plan.logs_rate) {
            return;
        }
        self.queue_log(|redaction| record::log_record(&log, redaction));
    }

    fn wants_spans(&self) -> bool {
        let plan = self.plan();
        plan.sends_traces()
            || plan.built_in_metrics
            || (plan.invocation_logs && plan.sends_logs())
            || plan.sends_tail()
    }

    fn wants_data_points(&self) -> bool {
        let plan = self.plan();
        plan.dataset_metrics || plan.dataset_points
    }

    fn data_points(&self, dataset: &Arc<TapDataset>, points: Vec<TapDataPoint>) {
        let plan = self.plan();
        // A store keeps points as written even when no destination takes
        // the aggregated metrics.
        let dataset_metrics = plan.dataset_metrics;
        if !dataset_metrics && !plan.dataset_points {
            return;
        }
        for lane in self.lanes_for(ObservabilitySignalKind::DataPoints) {
            let config = lane.config();
            for point in &points {
                let record = record::data_point_record(dataset, point, config.redaction);
                let bytes = log_size(&record, config.encoding);
                let time = record.record.time_unix_nano;
                lane.push(Item::DataPoint(record), bytes, 1, time);
            }
        }
        if !dataset_metrics {
            return;
        }
        if self.inner.datasets.record(dataset, &points) {
            tracing::warn!(
                plugin = %dataset.plugin_key,
                dataset = %dataset.dataset,
                limit = crate::datasets::MAX_DATASET_SERIES,
                "a metrics dataset has more attribute sets than the host keeps; the rest are \
                 counted in one series marked otel.metric.overflow"
            );
        }
    }

    fn span(&self, data: SpanData) {
        let plan = self.plan();
        if plan.built_in_metrics {
            self.inner.metrics.record_span(&data);
        }
        if plan.sends_tail() {
            if let Some(finished) = self.inner.tail.span(&data) {
                for lane in self.lanes_for(ObservabilitySignalKind::Tail) {
                    let config = lane.config();
                    if let Some(item) =
                        tail_item(&data, &finished, config.redaction, config.max_record_bytes)
                    {
                        // At most `max_record_bytes`; the array's commas
                        // fit in the batch envelope, and the body is
                        // checked against `max_batch_bytes` when built.
                        let bytes = item.len();
                        lane.push(Item::Tail(item), bytes, 1, record::nanos(data.start_time));
                    } else {
                        // Too large even without its logs: pushed at an
                        // impossible size, so the lane counts it dropped.
                        lane.push(Item::Tail(Vec::new()), usize::MAX, 1, 0);
                    }
                }
            }
        }
        let trace_id = data.span_context.trace_id().to_bytes();
        if plan.invocation_logs
            && plan.sends_logs()
            && record::InvocationKind::of_span(&data.name).is_some()
            && keep(Some(&trace_id), plan.logs_rate)
        {
            for lane in self.lanes_for(ObservabilitySignalKind::Logs) {
                let config = lane.config();
                if let Some(log) = record::invocation_log(&data, config.redaction) {
                    let bytes = log_size(&log, config.encoding);
                    let time = log.record.time_unix_nano;
                    lane.push(Item::Log(log), bytes, 1, time);
                }
            }
        }
        if plan.sends_traces() && keep(Some(&trace_id), plan.traces_rate) {
            for lane in self.lanes_for(ObservabilitySignalKind::Traces) {
                let config = lane.config();
                let span = record::span(data.clone(), config.redaction);
                let bytes = record_size(&span, config.encoding);
                let time = span.start_time_unix_nano;
                lane.push(Item::Span(span), bytes, 1, time);
            }
        }
    }
}

#[cfg(test)]
#[path = "pipeline_tests.rs"]
mod tests;
