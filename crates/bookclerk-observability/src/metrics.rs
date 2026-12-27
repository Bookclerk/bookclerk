//! Built-in metrics, the host's analog of Cloudflare's Workers metrics.
//!
//! One OpenTelemetry SDK meter provider per process records them from the
//! spans that end a unit of work, so no code outside this crate changes to
//! feed them. Two manual readers, one cumulative and one delta, are
//! collected every `metrics.interval` for the destinations that chose each
//! temporality. A second provider with exponential histograms records
//! beside the first from the moment a destination asks for them, since the
//! SDK picks the buckets per provider. Dimensions never hold titles, paths,
//! account ids or user ids, so cardinality stays bounded and nothing
//! personal sits in a label.

use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use bookclerk_plugin_manifest::{HistogramKind, TemporalityKind};
use opentelemetry::metrics::{Counter, Histogram, MeterProvider as _};
use opentelemetry::KeyValue;
use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::metrics::data::ResourceMetrics;
use opentelemetry_sdk::metrics::reader::MetricReader;
use opentelemetry_sdk::metrics::{
    Aggregation, Instrument, InstrumentKind, ManualReader, Pipeline, SdkMeterProvider, Stream,
    Temporality,
};
use opentelemetry_sdk::trace::SpanData;

use crate::exponential::{MAX_BUCKETS, MAX_SCALE};
use crate::record::{attribute, status_code, InvocationKind, Outcome, PLUGIN_ATTRIBUTE};

/// Instrumentation scope of the built-in metrics.
pub const METRICS_SCOPE: &str = "bookclerk";

/// Histogram bucket bounds for durations, in seconds: 5 ms to 5 min.
const DURATION_BOUNDS: [f64; 14] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 300.0,
];

/// Histogram bucket bounds for store downloads, in seconds: 1 s to 2 h.
const DOWNLOAD_SECONDS_BOUNDS: [f64; 12] = [
    1.0, 5.0, 10.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1200.0, 1800.0, 3600.0, 7200.0,
];

/// Histogram bucket bounds for store downloads, in bytes: 1 MB to 5 GB.
const DOWNLOAD_BYTES_BOUNDS: [f64; 11] =
    [1e6, 5e6, 1e7, 2.5e7, 5e7, 1e8, 2.5e8, 5e8, 1e9, 2.5e9, 5e9];

/// Span of one store download, from the storefront call to the last byte.
/// Finished ones carry `plugin`, `format` and `bytes`.
const DOWNLOAD_SPAN: &str = "store.download";

/// A manual reader the provider and this module share.
#[derive(Debug, Clone)]
struct SharedReader(Arc<ManualReader>);

impl MetricReader for SharedReader {
    fn register_pipeline(&self, pipeline: Weak<Pipeline>) {
        self.0.register_pipeline(pipeline);
    }

    fn collect(&self, rm: &mut ResourceMetrics) -> OTelSdkResult {
        self.0.collect(rm)
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.0.force_flush()
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.0.shutdown_with_timeout(timeout)
    }

    fn temporality(&self, kind: InstrumentKind) -> Temporality {
        self.0.temporality(kind)
    }
}

/// The built-in metrics, with explicit histogram buckets and, once a
/// destination asks, with exponential ones too.
#[derive(Debug)]
pub struct BuiltInMetrics {
    /// The instruments whose histograms have explicit bounds.
    explicit: Instruments,
    /// The instruments whose histograms are exponential, from the first
    /// [`Self::keep_exponential`] on.
    exponential: OnceLock<Instruments>,
}

/// The built-in instruments of one provider and their readers.
#[derive(Debug)]
struct Instruments {
    /// Keeps the instruments alive.
    _provider: SdkMeterProvider,
    /// Reader for destinations that want cumulative sums.
    cumulative: Arc<ManualReader>,
    /// Reader for destinations that want delta sums.
    delta: Arc<ManualReader>,
    /// `bookclerk.invocations`.
    invocations: Counter<u64>,
    /// `bookclerk.invocation.duration`, seconds.
    invocation_duration: Histogram<f64>,
    /// `http.server.request.duration`, seconds.
    http_duration: Histogram<f64>,
    /// `bookclerk.job.duration`, seconds.
    job_duration: Histogram<f64>,
    /// `bookclerk.download.duration`, seconds.
    download_duration: Histogram<f64>,
    /// `bookclerk.download.size`, bytes.
    download_size: Histogram<u64>,
    /// `bookclerk.observability.dropped`.
    dropped: Counter<u64>,
}

impl Default for BuiltInMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl Instruments {
    /// Creates the provider, its two readers and the instruments, whose
    /// histograms keep the buckets `histograms` names.
    fn new(histograms: HistogramKind) -> Self {
        let cumulative = Arc::new(
            ManualReader::builder()
                .with_temporality(Temporality::Cumulative)
                .build(),
        );
        let delta = Arc::new(
            ManualReader::builder()
                .with_temporality(Temporality::Delta)
                .build(),
        );
        let builder = SdkMeterProvider::builder()
            .with_reader(SharedReader(cumulative.clone()))
            .with_reader(SharedReader(delta.clone()));
        let provider = match histograms {
            HistogramKind::Explicit => builder.build(),
            HistogramKind::Exponential => builder.with_view(exponential_view).build(),
        };
        let meter = provider.meter(METRICS_SCOPE);
        let histogram = |name: &'static str, description: &'static str, bounds: &[f64]| {
            meter
                .f64_histogram(name)
                .with_unit("s")
                .with_description(description)
                .with_boundaries(bounds.to_vec())
                .build()
        };
        let seconds = |name, description| histogram(name, description, &DURATION_BOUNDS);
        Self {
            invocations: meter
                .u64_counter("bookclerk.invocations")
                .with_description("Units of work finished, by kind and outcome")
                .build(),
            invocation_duration: seconds(
                "bookclerk.invocation.duration",
                "Wall time of each unit of work",
            ),
            http_duration: seconds("http.server.request.duration", "Duration of web requests"),
            job_duration: seconds("bookclerk.job.duration", "Duration of job runs"),
            download_duration: histogram(
                "bookclerk.download.duration",
                "Time each finished store download took",
                &DOWNLOAD_SECONDS_BOUNDS,
            ),
            download_size: meter
                .u64_histogram("bookclerk.download.size")
                .with_unit("By")
                .with_description("Bytes each finished store download brought in")
                .with_boundaries(DOWNLOAD_BYTES_BOUNDS.to_vec())
                .build(),
            dropped: meter
                .u64_counter("bookclerk.observability.dropped")
                .with_description("Records an observability destination lost")
                .build(),
            _provider: provider,
            cumulative,
            delta,
        }
    }
}

/// The SDK view that gives every histogram exponential buckets.
fn exponential_view(instrument: &Instrument) -> Option<Stream> {
    if instrument.kind() != InstrumentKind::Histogram {
        return None;
    }
    Stream::builder()
        .with_aggregation(Aggregation::Base2ExponentialHistogram {
            max_size: u32::from(MAX_BUCKETS),
            max_scale: i8::try_from(MAX_SCALE).ok()?,
            record_min_max: true,
        })
        .build()
        .ok()
}

impl BuiltInMetrics {
    /// Creates the instruments with explicit histogram buckets.
    #[must_use]
    pub fn new() -> Self {
        Self {
            explicit: Instruments::new(HistogramKind::Explicit),
            exponential: OnceLock::new(),
        }
    }

    /// Starts recording exponential histograms as well, for the rest of
    /// the process. Their counts start here, as do those of the counters
    /// sent with them.
    pub fn keep_exponential(&self) {
        let _ = self
            .exponential
            .get_or_init(|| Instruments::new(HistogramKind::Exponential));
    }

    /// The instruments that record now.
    fn instruments(&self) -> impl Iterator<Item = &Instruments> {
        std::iter::once(&self.explicit).chain(self.exponential.get())
    }

    /// Records a finished span, when it ends a unit of work or a store
    /// download.
    pub fn record_span(&self, span: &SpanData) {
        for instruments in self.instruments() {
            instruments.record_span(span);
        }
    }

    /// Counts records a destination lost.
    pub fn record_dropped(&self, destination: &str, signal: &'static str, records: u64) {
        for instruments in self.instruments() {
            instruments.record_dropped(destination, signal, records);
        }
    }

    /// Collects one interval in `temporality`, its histograms with the
    /// buckets `histograms` names.
    ///
    /// # Returns
    ///
    /// The request, or `None` when nothing was recorded, the reader failed,
    /// or exponential buckets are asked for before
    /// [`Self::keep_exponential`].
    #[must_use]
    pub fn collect(
        &self,
        temporality: TemporalityKind,
        histograms: HistogramKind,
    ) -> Option<ExportMetricsServiceRequest> {
        match histograms {
            HistogramKind::Explicit => Some(&self.explicit),
            HistogramKind::Exponential => self.exponential.get(),
        }?
        .collect(temporality)
    }
}

impl Instruments {
    /// Records a finished span, when it ends a unit of work or a store
    /// download.
    fn record_span(&self, span: &SpanData) {
        if span.name == DOWNLOAD_SPAN {
            self.record_download(span);
            return;
        }
        let Some(kind) = InvocationKind::of_span(&span.name) else {
            return;
        };
        let outcome = Outcome::of_span(span);
        let seconds = span_seconds(span);
        let mut dims = vec![
            KeyValue::new("kind", kind.as_str()),
            KeyValue::new("outcome", outcome.as_str()),
        ];
        if let Some(plugin) = attribute(span, "plugin") {
            dims.push(KeyValue::new(PLUGIN_ATTRIBUTE, plugin.into_owned()));
        }
        if kind == InvocationKind::PluginCall {
            if let Some(method) = attribute(span, "method") {
                dims.push(KeyValue::new("method", method.into_owned()));
            }
        }
        self.invocations.add(1, &dims);
        self.invocation_duration.record(seconds, &dims);
        match kind {
            InvocationKind::Request => {
                let mut http = vec![
                    KeyValue::new(
                        "http.request.method",
                        attribute(span, "method").map_or_else(String::new, |m| m.into_owned()),
                    ),
                    KeyValue::new(
                        "http.route",
                        attribute(span, "route").map_or_else(String::new, |r| r.into_owned()),
                    ),
                ];
                if let Some(code) = status_code(span) {
                    http.push(KeyValue::new("http.response.status_code", i64::from(code)));
                }
                self.http_duration.record(seconds, &http);
            }
            InvocationKind::Job => {
                self.job_duration.record(
                    seconds,
                    &[
                        KeyValue::new(
                            "kind",
                            attribute(span, "job_kind")
                                .map_or_else(String::new, |k| k.into_owned()),
                        ),
                        KeyValue::new("outcome", outcome.as_str()),
                    ],
                );
            }
            InvocationKind::Event | InvocationKind::Scheduled | InvocationKind::PluginCall => {}
        }
    }

    /// Records the size and duration of a store download that finished; one
    /// that failed or was cancelled is not counted.
    fn record_download(&self, span: &SpanData) {
        if Outcome::of_span(span) != Outcome::Ok {
            return;
        }
        let (Some(plugin), Some(format), Some(bytes)) = (
            attribute(span, "plugin"),
            attribute(span, "format"),
            attribute(span, "bytes").and_then(|bytes| bytes.parse::<u64>().ok()),
        ) else {
            return;
        };
        let dims = [
            KeyValue::new(PLUGIN_ATTRIBUTE, plugin.into_owned()),
            KeyValue::new("format", format.into_owned()),
        ];
        self.download_duration.record(span_seconds(span), &dims);
        self.download_size.record(bytes, &dims);
    }

    /// Counts records a destination lost.
    fn record_dropped(&self, destination: &str, signal: &'static str, records: u64) {
        if records > 0 {
            self.dropped.add(
                records,
                &[
                    KeyValue::new("destination", destination.to_string()),
                    KeyValue::new("signal", signal),
                ],
            );
        }
    }

    /// Collects one interval in `temporality`, or `None` when nothing was
    /// recorded or the reader failed.
    fn collect(&self, temporality: TemporalityKind) -> Option<ExportMetricsServiceRequest> {
        let reader = match temporality {
            TemporalityKind::Cumulative => &self.cumulative,
            TemporalityKind::Delta => &self.delta,
        };
        let mut metrics = ResourceMetrics::default();
        reader.collect(&mut metrics).ok()?;
        let request = ExportMetricsServiceRequest::from(&metrics);
        (data_points(&request) > 0).then_some(request)
    }
}

/// How long a finished span took, in seconds.
fn span_seconds(span: &SpanData) -> f64 {
    span.end_time
        .duration_since(span.start_time)
        .unwrap_or_default()
        .as_secs_f64()
}

/// Data points in a metrics export request.
#[must_use]
pub fn data_points(request: &ExportMetricsServiceRequest) -> usize {
    use opentelemetry_proto::tonic::metrics::v1::metric::Data;
    request
        .resource_metrics
        .iter()
        .flat_map(|r| &r.scope_metrics)
        .flat_map(|s| &s.metrics)
        .map(|m| match &m.data {
            Some(Data::Gauge(g)) => g.data_points.len(),
            Some(Data::Sum(s)) => s.data_points.len(),
            Some(Data::Histogram(h)) => h.data_points.len(),
            Some(Data::ExponentialHistogram(h)) => h.data_points.len(),
            Some(Data::Summary(s)) => s.data_points.len(),
            None => 0,
        })
        .sum()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use opentelemetry::trace::{
        SpanContext, SpanId, SpanKind, Status, TraceFlags, TraceId, TraceState,
    };
    use opentelemetry::InstrumentationScope;
    use opentelemetry_sdk::trace::{SpanEvents, SpanLinks};
    use std::time::SystemTime;

    /// A finished span named `name` with `attributes`, lasting 250 ms.
    pub(crate) fn finished(name: &'static str, attributes: Vec<KeyValue>) -> SpanData {
        let start = SystemTime::now();
        SpanData {
            span_context: SpanContext::new(
                TraceId::from_bytes([7; 16]),
                SpanId::from_bytes([8; 8]),
                TraceFlags::SAMPLED,
                false,
                TraceState::default(),
            ),
            parent_span_id: SpanId::INVALID,
            parent_span_is_remote: false,
            span_kind: SpanKind::Internal,
            name: name.into(),
            start_time: start,
            end_time: start + Duration::from_millis(250),
            attributes,
            dropped_attributes_count: 0,
            events: SpanEvents::default(),
            links: SpanLinks::default(),
            status: Status::Unset,
            instrumentation_scope: InstrumentationScope::builder("test").build(),
        }
    }

    #[test]
    fn units_of_work_become_counts_and_durations() {
        let metrics = BuiltInMetrics::new();
        metrics.record_span(&finished(
            "http.request",
            vec![
                KeyValue::new("method", "GET"),
                KeyValue::new("route", "/api/works/{id}"),
                KeyValue::new("status", 503_i64),
            ],
        ));
        metrics.record_span(&finished("db.batch", vec![]));
        let request = metrics
            .collect(TemporalityKind::Cumulative, HistogramKind::Explicit)
            .unwrap();
        let names: Vec<_> = request.resource_metrics[0].scope_metrics[0]
            .metrics
            .iter()
            .map(|m| m.name.as_str())
            .collect();
        assert!(names.contains(&"bookclerk.invocations"), "{names:?}");
        assert!(names.contains(&"http.server.request.duration"), "{names:?}");
        let json = serde_json::to_string(&request).unwrap();
        assert!(json.contains("exception"), "a 503 is an exception");
        assert!(json.contains("/api/works/{id}"));
        assert!(data_points(&request) >= 3);
    }

    #[test]
    fn delta_collections_reset_and_cumulative_ones_do_not() {
        let metrics = BuiltInMetrics::new();
        metrics.record_dropped("grafana", "logs", 4);
        assert!(metrics
            .collect(TemporalityKind::Delta, HistogramKind::Explicit)
            .is_some());
        assert!(metrics
            .collect(TemporalityKind::Delta, HistogramKind::Explicit)
            .is_none());
        assert!(metrics
            .collect(TemporalityKind::Cumulative, HistogramKind::Explicit)
            .is_some());
        assert!(metrics
            .collect(TemporalityKind::Cumulative, HistogramKind::Explicit)
            .is_some());
    }

    #[test]
    fn plugin_calls_and_jobs_carry_their_dimensions() {
        let metrics = BuiltInMetrics::default();
        metrics.record_span(&finished(
            "plugin.call",
            vec![
                KeyValue::new("plugin", "libro"),
                KeyValue::new("method", "storefront"),
            ],
        ));
        metrics.record_span(&finished(
            "job",
            vec![KeyValue::new("job_kind", "library.scan")],
        ));
        metrics.record_span(&finished("event.deliver", vec![]));
        metrics.record_span(&finished("http.request", vec![]));
        metrics.record_dropped("grafana", "logs", 0);
        let request = metrics
            .collect(TemporalityKind::Delta, HistogramKind::Explicit)
            .unwrap();
        let json = serde_json::to_string(&request).unwrap();
        for needle in [
            "libro",
            "storefront",
            "library.scan",
            "bookclerk.job.duration",
            "event",
        ] {
            assert!(json.contains(needle), "{needle}");
        }
        assert!(!json.contains("bookclerk.observability.dropped"));
        let mut rm = ResourceMetrics::default();
        let reader = SharedReader(Arc::new(ManualReader::builder().build()));
        assert!(reader.collect(&mut rm).is_err(), "unregistered reader");
        let _ = reader.force_flush();
    }

    #[test]
    fn only_finished_downloads_are_measured() {
        use opentelemetry_proto::tonic::metrics::v1::metric::Data;
        let metrics = BuiltInMetrics::new();
        let download = |bytes: opentelemetry::Value, outcome: &'static str| {
            finished(
                "store.download",
                vec![
                    KeyValue::new("plugin", "libro"),
                    KeyValue::new("format", "mp3"),
                    KeyValue::new("bytes", bytes),
                    KeyValue::new("outcome", outcome),
                ],
            )
        };
        metrics.record_span(&download(300_i64.into(), "ok"));
        // An unsigned field may reach the span as text.
        metrics.record_span(&download("200".into(), "ok"));
        metrics.record_span(&download(1_i64.into(), "exception"));
        metrics.record_span(&download(1_i64.into(), "canceled"));
        metrics.record_span(&finished("store.download", vec![]));
        let request = metrics
            .collect(TemporalityKind::Delta, HistogramKind::Explicit)
            .unwrap();
        let found: Vec<_> = request.resource_metrics[0].scope_metrics[0]
            .metrics
            .iter()
            .map(|metric| {
                let Some(Data::Histogram(histogram)) = &metric.data else {
                    panic!("{} is not a histogram", metric.name);
                };
                assert_eq!(histogram.data_points.len(), 1, "{}", metric.name);
                let point = &histogram.data_points[0];
                let mut keys: Vec<_> = point.attributes.iter().map(|kv| kv.key.as_str()).collect();
                keys.sort_unstable();
                assert_eq!(keys, [PLUGIN_ATTRIBUTE, "format"]);
                (
                    metric.name.as_str(),
                    metric.unit.as_str(),
                    point.count,
                    point.sum,
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("bookclerk.download.duration", "s", 2, Some(0.5)),
                ("bookclerk.download.size", "By", 2, Some(500.0)),
            ]
        );
    }

    #[test]
    fn exponential_histograms_are_kept_once_asked_for() {
        use opentelemetry_proto::tonic::metrics::v1::metric::Data;
        let metrics = BuiltInMetrics::new();
        let job = || finished("job", vec![KeyValue::new("job_kind", "library.scan")]);
        metrics.record_span(&job());
        let exponential = |temporality| metrics.collect(temporality, HistogramKind::Exponential);
        assert!(exponential(TemporalityKind::Delta).is_none());
        metrics.keep_exponential();
        metrics.record_span(&job());
        metrics.record_span(&job());
        metrics.keep_exponential();
        metrics.record_dropped("azure", "metrics", 2);
        for temporality in [TemporalityKind::Delta, TemporalityKind::Cumulative] {
            let request = exponential(temporality).unwrap();
            let duration = request.resource_metrics[0].scope_metrics[0]
                .metrics
                .iter()
                .find(|metric| metric.name == "bookclerk.job.duration")
                .unwrap();
            let Some(Data::ExponentialHistogram(histogram)) = &duration.data else {
                panic!("{duration:?}");
            };
            let point = &histogram.data_points[0];
            assert_eq!((point.count, point.sum), (2, Some(0.5)));
            assert_eq!((point.min, point.max), (Some(0.25), Some(0.25)));
            // One value repeated keeps the finest scale and one bucket.
            assert_eq!(point.scale, i32::from(MAX_SCALE));
            assert_eq!(point.positive.as_ref().unwrap().bucket_counts, [2]);
            let json = serde_json::to_string(&request).unwrap();
            assert!(json.contains("bookclerk.observability.dropped"));
            assert!(!json.contains("explicitBounds"), "{json}");
        }
        // The explicit histograms still hold every record.
        let request = metrics
            .collect(TemporalityKind::Delta, HistogramKind::Explicit)
            .unwrap();
        let json = serde_json::to_string(&request).unwrap();
        assert!(json.contains("explicitBounds"));
        assert!(!json.contains("exponentialHistogram"));
    }

    #[test]
    fn every_kind_of_metric_counts_its_points() {
        use opentelemetry_proto::tonic::metrics::v1::{
            metric::Data, ExponentialHistogram, ExponentialHistogramDataPoint, Gauge, Metric,
            NumberDataPoint, ResourceMetrics as Rm, ScopeMetrics, Summary, SummaryDataPoint,
        };
        let metric = |data| Metric {
            data,
            ..Metric::default()
        };
        let request = ExportMetricsServiceRequest {
            resource_metrics: vec![Rm {
                scope_metrics: vec![ScopeMetrics {
                    metrics: vec![
                        metric(Some(Data::Gauge(Gauge {
                            data_points: vec![NumberDataPoint::default(); 2],
                        }))),
                        metric(Some(Data::ExponentialHistogram(ExponentialHistogram {
                            data_points: vec![ExponentialHistogramDataPoint::default()],
                            aggregation_temporality: 0,
                        }))),
                        metric(Some(Data::Summary(Summary {
                            data_points: vec![SummaryDataPoint::default(); 3],
                        }))),
                        metric(None),
                    ],
                    ..ScopeMetrics::default()
                }],
                ..Rm::default()
            }],
        };
        assert_eq!(data_points(&request), 6);
    }
}
