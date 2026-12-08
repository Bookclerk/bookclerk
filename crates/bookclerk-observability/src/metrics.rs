//! Built-in metrics, the host's analog of Cloudflare's Workers metrics.
//!
//! One OpenTelemetry SDK meter provider per process records them from the
//! spans that end a unit of work, so no code outside this crate changes to
//! feed them. Two manual readers, one cumulative and one delta, are
//! collected every `metrics.interval` for the destinations that chose each
//! temporality. Dimensions never hold titles, paths, account ids or user
//! ids, so cardinality stays bounded and nothing personal sits in a label.

use std::sync::{Arc, Weak};
use std::time::Duration;

use bookclerk_plugin_manifest::TemporalityKind;
use opentelemetry::metrics::{Counter, Histogram, MeterProvider as _};
use opentelemetry::KeyValue;
use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::metrics::data::ResourceMetrics;
use opentelemetry_sdk::metrics::reader::MetricReader;
use opentelemetry_sdk::metrics::{
    InstrumentKind, ManualReader, Pipeline, SdkMeterProvider, Temporality,
};
use opentelemetry_sdk::trace::SpanData;

use crate::record::{attribute, status_code, InvocationKind, Outcome, PLUGIN_ATTRIBUTE};

/// Instrumentation scope of the built-in metrics.
pub const METRICS_SCOPE: &str = "bookclerk";

/// Histogram bucket bounds for durations, in seconds: 5 ms to 5 min.
const DURATION_BOUNDS: [f64; 14] = [
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 300.0,
];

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

/// The built-in instruments and their readers.
#[derive(Debug)]
pub struct BuiltInMetrics {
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
    /// `bookclerk.observability.dropped`.
    dropped: Counter<u64>,
}

impl Default for BuiltInMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl BuiltInMetrics {
    /// Creates the provider, its two readers and the instruments.
    #[must_use]
    pub fn new() -> Self {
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
        let provider = SdkMeterProvider::builder()
            .with_reader(SharedReader(cumulative.clone()))
            .with_reader(SharedReader(delta.clone()))
            .build();
        let meter = provider.meter(METRICS_SCOPE);
        let seconds = |name: &'static str, description: &'static str| {
            meter
                .f64_histogram(name)
                .with_unit("s")
                .with_description(description)
                .with_boundaries(DURATION_BOUNDS.to_vec())
                .build()
        };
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
            dropped: meter
                .u64_counter("bookclerk.observability.dropped")
                .with_description("Records an observability destination lost")
                .build(),
            _provider: provider,
            cumulative,
            delta,
        }
    }

    /// Records a finished span, when it ends a unit of work.
    pub fn record_span(&self, span: &SpanData) {
        let Some(kind) = InvocationKind::of_span(&span.name) else {
            return;
        };
        let outcome = Outcome::of_span(span);
        let seconds = span
            .end_time
            .duration_since(span.start_time)
            .unwrap_or_default()
            .as_secs_f64();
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

    /// Counts records a destination lost.
    pub fn record_dropped(&self, destination: &str, signal: &'static str, records: u64) {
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
    #[must_use]
    pub fn collect(&self, temporality: TemporalityKind) -> Option<ExportMetricsServiceRequest> {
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
        let request = metrics.collect(TemporalityKind::Cumulative).unwrap();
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
        assert!(metrics.collect(TemporalityKind::Delta).is_some());
        assert!(metrics.collect(TemporalityKind::Delta).is_none());
        assert!(metrics.collect(TemporalityKind::Cumulative).is_some());
        assert!(metrics.collect(TemporalityKind::Cumulative).is_some());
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
        let request = metrics.collect(TemporalityKind::Delta).unwrap();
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
