//! The observability tap: a copy of the host's own logs and finished spans,
//! after redaction, for the daemon's observability destinations.
//!
//! The tap knows nothing about any platform. It is a sink beside stderr, the
//! OS facility and the diagnostics ring:
//!
//! - [`TapLayer`] copies each event a [`TelemetrySink`] wants into a
//!   [`TapLog`], with its fields redacted the way every sink redacts them.
//! - [`TapSpanProcessor`] sits in the OpenTelemetry SDK provider that mints
//!   Bookclerk's trace ids ([`crate::trace_context::otel_layer`]) and hands
//!   each finished span, its string attributes and error description
//!   redacted, to the sink.
//!
//! Nothing is copied until the daemon installs a sink with [`install_sink`],
//! and then only what [`TelemetrySink::wants_log`] and
//! [`TelemetrySink::wants_spans`] ask for, so the tap costs one atomic load
//! per event and per span while no destination is configured.
//!
//! Sending must never feed itself: work done while a batch is sent runs in
//! [`send_span`], a root span whose trace is not sampled, so the SDK records
//! none of its spans and the tap copies none of its events.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use opentelemetry::trace::{
    SpanContext, SpanId, Status, TraceContextExt as _, TraceFlags, TraceId, TraceState,
};
use opentelemetry::{KeyValue, Value};
use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::trace::{SpanData, SpanProcessor};
use tracing::field::{Field, Visit};
use tracing::{Event, Level, Subscriber};
use tracing_opentelemetry::OpenTelemetrySpanExt as _;
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::registry::LookupSpan;

use crate::redact::{redact_field_value, redact_str};

/// Name of the root span sending runs in ([`send_span`]); events inside it
/// are never tapped.
pub const SEND_SPAN_NAME: &str = "observability.send";

/// One log the tap copied, redacted.
#[derive(Debug, Clone, PartialEq)]
pub struct TapLog {
    /// When the event happened, in nanoseconds since the Unix epoch.
    pub time_unix_nano: u64,
    /// The event's level.
    pub level: Level,
    /// The event's tracing target (`bookclerk_library::jobs`), sent as the
    /// instrumentation scope.
    pub target: String,
    /// The redacted `message` field, empty when the event has none.
    pub message: String,
    /// The event's other fields, redacted, in recording order.
    pub fields: Vec<(String, String)>,
    /// The trace the event belongs to, when it is inside a traced span.
    pub trace_id: Option<[u8; 16]>,
    /// The span the event belongs to, when it is inside a traced span.
    pub span_id: Option<[u8; 8]>,
    /// The plugin key when the event is a plugin's output (its `plugin`
    /// field, or the nearest span's).
    pub plugin: Option<String>,
}

/// How the values of one dataset double combine into a metric, as the
/// plugin's `[[metrics.datasets.doubles]]` row declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TapAggregation {
    /// A running sum (an OTLP sum, not monotonic).
    Sum,
    /// A distribution (an OTLP histogram).
    Histogram,
    /// The latest value (an OTLP gauge).
    LastValue,
    /// The largest value of the interval (an OTLP gauge).
    Max,
}

/// The meaning of one double of a dataset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TapDouble {
    /// Metric name suffix: the metric is `<dataset>.<name>`.
    pub name: String,
    /// How the values of one interval combine.
    pub aggregation: TapAggregation,
    /// UCUM unit, empty for none.
    pub unit: String,
}

/// One plugin's `[[metrics.datasets]]` row, as the aggregation needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TapDataset {
    /// Plugin id, sent as the instrumentation scope.
    pub plugin_id: String,
    /// Plugin key, sent as the `bookclerk.plugin` attribute.
    pub plugin_key: String,
    /// Dataset name, the metric name prefix.
    pub dataset: String,
    /// Attribute names of `blob1` onwards; later blobs are `blob<N>`.
    pub blobs: Vec<String>,
    /// Meanings of `double1` onwards; later doubles are summed `double<N>`.
    pub doubles: Vec<TapDouble>,
}

/// One data point a plugin wrote, validated, sampled and redacted.
#[derive(Debug, Clone, PartialEq)]
pub struct TapDataPoint {
    /// When the host took the point, in nanoseconds since the Unix epoch.
    pub time_unix_nano: u64,
    /// Blob values in position order, secrets redacted; `None` for a blob
    /// the plugin left null.
    pub blobs: Vec<Option<String>>,
    /// Double values in position order, all finite.
    pub doubles: Vec<f64>,
    /// The point's index (its sampling key), secrets redacted; `None` when
    /// it has none. Only a local store keeps it; metrics never carry it.
    pub index: Option<String>,
    /// How many written points this one stands for (1 when unsampled; a
    /// power of two otherwise).
    pub sample_interval: u32,
}

/// Where the tap sends what it copies: the daemon's observability pipeline.
///
/// Calls arrive on whatever thread logged or ended a span, so every method
/// must be quick and must not log.
pub trait TelemetrySink: Send + Sync + 'static {
    /// Whether any logs destination wants an event at `level` from
    /// `target`; answered before the event's fields are read.
    fn wants_log(&self, level: &Level, target: &str) -> bool;

    /// Takes one copied log.
    fn log(&self, record: TapLog);

    /// Whether any traces destination wants finished spans.
    fn wants_spans(&self) -> bool;

    /// Takes one finished span, its string attributes redacted.
    fn span(&self, span: SpanData);

    /// Whether any metrics destination wants plugins' custom data points.
    fn wants_data_points(&self) -> bool {
        false
    }

    /// Takes data points one plugin wrote to one dataset.
    fn data_points(&self, dataset: &Arc<TapDataset>, points: Vec<TapDataPoint>) {
        let _ = (dataset, points);
    }
}

/// Whether an installed sink wants plugins' custom data points, so a
/// plugin host can skip the work of sampling and redacting them.
#[must_use]
pub fn wants_data_points() -> bool {
    sink().is_some_and(|sink| sink.wants_data_points())
}

/// Hands data points one plugin wrote to the installed sink, if it wants
/// them.
///
/// # Arguments
///
/// * `dataset` - The dataset the points belong to.
/// * `points` - The points, validated, sampled and redacted.
pub fn send_data_points(dataset: &Arc<TapDataset>, points: Vec<TapDataPoint>) {
    if points.is_empty() {
        return;
    }
    if let Some(sink) = sink().filter(|sink| sink.wants_data_points()) {
        sink.data_points(dataset, points);
    }
}

/// Whether a sink is installed: read on every event and span end, so the tap
/// costs one load while observability is off.
static ACTIVE: AtomicBool = AtomicBool::new(false);

/// The installed sink.
static SINK: RwLock<Option<Arc<dyn TelemetrySink>>> = RwLock::new(None);

/// Installs (or, with `None`, removes) the sink the tap copies into.
///
/// # Arguments
///
/// * `sink` - The daemon's pipeline, or `None` to stop copying.
pub fn install_sink(sink: Option<Arc<dyn TelemetrySink>>) {
    let active = sink.is_some();
    *SINK.write().unwrap_or_else(PoisonError::into_inner) = sink;
    ACTIVE.store(active, Ordering::Release);
}

/// The installed sink, when there is one.
fn sink() -> Option<Arc<dyn TelemetrySink>> {
    if !ACTIVE.load(Ordering::Acquire) {
        return None;
    }
    SINK.read().unwrap_or_else(PoisonError::into_inner).clone()
}

/// A root span for sending telemetry: its trace is not sampled, so the
/// OpenTelemetry SDK records none of the spans under it (a destination
/// plugin's `plugin.call` included) and [`TapLayer`] copies none of the
/// events inside it.
///
/// # Returns
///
/// The span, not yet entered. Run the send with `.instrument(span)`.
#[must_use]
pub fn send_span() -> tracing::Span {
    let span = crate::root_span!("observability.send");
    let trace_id = TraceId::from_bytes(random_bytes());
    let span_id = SpanId::from_bytes(random_bytes());
    let context = SpanContext::new(
        trace_id,
        span_id,
        TraceFlags::default(),
        true,
        TraceState::default(),
    );
    let _ = span.set_parent(opentelemetry::Context::new().with_remote_span_context(context));
    span
}

/// Random bytes for a [`send_span`] parent, never all zeros (an invalid id).
fn random_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    for chunk in out.chunks_mut(8) {
        let value = rand_u64().to_le_bytes();
        chunk.copy_from_slice(&value[..chunk.len()]);
    }
    if out.iter().all(|b| *b == 0) {
        out[0] = 1;
    }
    out
}

/// A random 64-bit value from the standard library's randomly keyed hasher.
fn rand_u64() -> u64 {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher as _, Hasher as _};
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u128(now_unix_nano().into());
    hasher.finish()
}

/// Now, in nanoseconds since the Unix epoch (zero before it).
fn now_unix_nano() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// The tracing layer that copies events into the installed sink.
///
/// Add it after [`crate::trace_context::trace_id_layer`], so the ids are on
/// each span, and after the diagnostics layer, whose span fields it reads
/// for a plugin key.
#[derive(Debug, Default, Clone, Copy)]
pub struct TapLayer;

impl<S> Layer<S> for TapLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let Some(sink) = sink() else {
            return;
        };
        let metadata = event.metadata();
        if !sink.wants_log(metadata.level(), metadata.target()) {
            return;
        }
        let mut plugin = None;
        if let Some(scope) = ctx.event_scope(event) {
            for span in scope {
                if span.name() == SEND_SPAN_NAME {
                    return;
                }
                if plugin.is_none() {
                    plugin = crate::diagnostics::span_field(&span, "plugin");
                }
            }
        }
        let mut visitor = TapVisitor::default();
        event.record(&mut visitor);
        if let Some(own) = visitor
            .fields
            .iter()
            .find(|(name, _)| name == "plugin")
            .map(|(_, value)| value.clone())
        {
            plugin = Some(own);
        }
        let ids = ctx
            .event_scope(event)
            .and_then(crate::trace_context::ids_in_scope);
        sink.log(TapLog {
            time_unix_nano: now_unix_nano(),
            level: *metadata.level(),
            target: metadata.target().to_owned(),
            message: visitor.message,
            fields: visitor.fields,
            trace_id: ids.as_ref().and_then(|ids| hex_bytes(&ids.trace_id)),
            span_id: ids.as_ref().and_then(|ids| hex_bytes(&ids.span_id)),
            plugin,
        });
    }
}

/// Lowercase hex to bytes; `None` for the wrong length or a bad digit.
fn hex_bytes<const N: usize>(hex: &str) -> Option<[u8; N]> {
    if hex.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// Collects an event's message and fields, redacted with
/// [`redact_field_value`].
#[derive(Default)]
struct TapVisitor {
    /// The redacted `message` field.
    message: String,
    /// The other fields, redacted.
    fields: Vec<(String, String)>,
}

impl TapVisitor {
    /// Stores one field's text after redaction.
    fn store(&mut self, field: &Field, raw: &str) {
        let redacted = redact_field_value(field.name(), raw);
        if field.name() == "message" {
            self.message = redacted;
        } else {
            self.fields.push((field.name().to_owned(), redacted));
        }
    }
}

impl Visit for TapVisitor {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.store(field, value);
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        let mut raw = String::new();
        let _ = write!(raw, "{value:?}");
        self.store(field, &raw);
    }
}

/// The span processor that hands finished spans to the installed sink.
///
/// It sits in the provider [`crate::trace_context::otel_layer`] builds, in
/// place of a network exporter. String attribute values are redacted with
/// [`redact_field_value`] under their key before the span leaves the
/// processor.
#[derive(Debug, Default)]
pub struct TapSpanProcessor;

impl SpanProcessor for TapSpanProcessor {
    fn on_start(&self, _span: &mut opentelemetry_sdk::trace::Span, _cx: &opentelemetry::Context) {}

    fn on_end(&self, mut span: SpanData) {
        // Diagnostics reports count units of work whether or not
        // observability is on; an unsampled trace (a telemetry send) is
        // not one.
        if span.span_context.is_sampled() {
            crate::report_telemetry::record(&span);
        }
        let Some(sink) = sink() else {
            return;
        };
        if !sink.wants_spans() || !span.span_context.is_sampled() {
            return;
        }
        redact_attributes(&mut span.attributes);
        redact_status(&mut span.status);
        sink.span(span);
    }

    fn force_flush(&self) -> OTelSdkResult {
        Ok(())
    }

    fn shutdown_with_timeout(&self, _timeout: std::time::Duration) -> OTelSdkResult {
        Ok(())
    }
}

/// Redacts every string attribute value under its key, as the other sinks
/// redact fields.
fn redact_attributes(attributes: &mut [KeyValue]) {
    for attribute in attributes.iter_mut() {
        if let Value::String(text) = &attribute.value {
            let redacted = redact_field_value(attribute.key.as_str(), text.as_str());
            if redacted != text.as_str() {
                attribute.value = Value::String(redacted.into());
            }
        }
    }
}

/// Scrubs secrets from an error status's description, which an error's
/// text (and so a secret it quotes) can reach.
fn redact_status(status: &mut Status) {
    if let Status::Error { description } = status {
        let redacted = redact_str(description);
        if redacted != description.as_ref() {
            *description = redacted.into();
        }
    }
}

#[cfg(test)]
mod tests;
