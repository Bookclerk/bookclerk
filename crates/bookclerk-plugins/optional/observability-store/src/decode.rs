//! Turns one OTLP protobuf export request into an Arrow record batch.
//!
//! The host hands the store each batch as the export request it would send
//! an OTLP/HTTP receiver, already redacted. [`decode`] flattens it into the
//! rows of one [`Table`]: resource and scope fields become columns, the
//! record's own attributes one JSON object. Decoding is sans-IO, so the unit
//! tests drive the same code the store runs.

use std::sync::Arc;

use datafusion::arrow::array::{
    ArrayRef, BooleanBuilder, Float64Builder, Int32Builder, Int64Builder, StringBuilder,
    TimestampNanosecondBuilder, UInt32Builder, UInt64Builder,
};
use datafusion::arrow::error::ArrowError;
use datafusion::arrow::record_batch::RecordBatch;
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{any_value, AnyValue, InstrumentationScope, KeyValue};
use opentelemetry_proto::tonic::metrics::v1::{metric, number_data_point};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::{span, status};
use prost::Message;
use serde_json::{Map, Value};

use crate::schema::{Table, DATA_POINT_COLUMNS};

/// The resource attribute that names the service.
const SERVICE_ATTRIBUTE: &str = "service.name";
/// The resource attribute that names the node (`service.instance.id`).
const NODE_ATTRIBUTE: &str = "service.instance.id";
/// The record attribute that names the plugin a record came from.
const PLUGIN_ATTRIBUTE: &str = "bookclerk.plugin";
/// The record attribute that names a data point's dataset.
const DATASET_ATTRIBUTE: &str = "bookclerk.dataset";
/// The record attribute that carries how many written points a kept one
/// stands for.
const SAMPLE_INTERVAL_ATTRIBUTE: &str = "_sample_interval";

/// Why a batch could not be decoded.
#[derive(Debug)]
pub enum DecodeError {
    /// The body is not the export request its signal names.
    Protobuf(prost::DecodeError),
    /// The rows did not fit the table's schema (a bug, not bad input).
    Arrow(ArrowError),
}

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Protobuf(err) => write!(f, "not an OTLP export request: {err}"),
            Self::Arrow(err) => write!(f, "could not build the rows: {err}"),
        }
    }
}

impl std::error::Error for DecodeError {}

impl From<prost::DecodeError> for DecodeError {
    fn from(err: prost::DecodeError) -> Self {
        Self::Protobuf(err)
    }
}

impl From<ArrowError> for DecodeError {
    fn from(err: ArrowError) -> Self {
        Self::Arrow(err)
    }
}

/// Decodes one export request of `table`'s signal into its rows.
///
/// # Arguments
///
/// * `table` - Which table the body's signal fills.
/// * `body` - One OTLP protobuf export request.
///
/// # Returns
///
/// The rows, in the table's schema; zero rows when the request holds none.
///
/// # Errors
///
/// [`DecodeError::Protobuf`] when the body is not the request the table
/// expects.
pub fn decode(table: Table, body: &[u8]) -> Result<RecordBatch, DecodeError> {
    match table {
        Table::Logs => decode_logs(&ExportLogsServiceRequest::decode(body)?),
        Table::Spans => decode_spans(&ExportTraceServiceRequest::decode(body)?),
        Table::Metrics => decode_metrics(&ExportMetricsServiceRequest::decode(body)?),
        Table::DataPoints => decode_data_points(&ExportLogsServiceRequest::decode(body)?),
    }
}

/// Where a record came from: its resource and scope, as columns.
#[derive(Default)]
struct Origin {
    /// The resource's `service.name`.
    service: Option<String>,
    /// The resource's `service.instance.id`.
    node: Option<String>,
    /// The instrumentation scope's name.
    scope: Option<String>,
}

impl Origin {
    /// The origin of records under `resource` and `scope`.
    fn new(resource: Option<&Resource>, scope: Option<&InstrumentationScope>) -> Self {
        let attributes = resource.map(|r| r.attributes.as_slice()).unwrap_or(&[]);
        Self {
            service: string_attribute(attributes, SERVICE_ATTRIBUTE),
            node: string_attribute(attributes, NODE_ATTRIBUTE),
            scope: scope
                .map(|s| s.name.clone())
                .filter(|name| !name.is_empty()),
        }
    }
}

/// The trailing origin columns every table shares.
struct OriginColumns {
    /// `scope`.
    scope: StringBuilder,
    /// `service`.
    service: StringBuilder,
    /// `node`.
    node: StringBuilder,
    /// `plugin`.
    plugin: StringBuilder,
    /// `attributes`, one JSON object per row.
    attributes: StringBuilder,
}

impl OriginColumns {
    /// Empty columns.
    fn new() -> Self {
        Self {
            scope: StringBuilder::new(),
            service: StringBuilder::new(),
            node: StringBuilder::new(),
            plugin: StringBuilder::new(),
            attributes: StringBuilder::new(),
        }
    }

    /// Appends one row's origin and attributes; `bookclerk.plugin` moves to
    /// its own column.
    fn push(&mut self, origin: &Origin, attributes: &[KeyValue]) {
        self.scope.append_option(origin.scope.as_deref());
        self.service.append_option(origin.service.as_deref());
        self.node.append_option(origin.node.as_deref());
        self.plugin
            .append_option(string_attribute(attributes, PLUGIN_ATTRIBUTE));
        self.attributes
            .append_value(attributes_json(attributes, PLUGIN_ATTRIBUTE));
    }

    /// The finished columns, in schema order.
    fn finish(mut self) -> [ArrayRef; 5] {
        [
            Arc::new(self.scope.finish()),
            Arc::new(self.service.finish()),
            Arc::new(self.node.finish()),
            Arc::new(self.plugin.finish()),
            Arc::new(self.attributes.finish()),
        ]
    }
}

/// A UTC nanosecond timestamp builder.
fn timestamps() -> TimestampNanosecondBuilder {
    TimestampNanosecondBuilder::new().with_timezone("UTC")
}

/// Nanoseconds since the epoch as Arrow stores them; times past 2262
/// saturate rather than wrap.
fn nanos(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// Rows of `logs`.
fn decode_logs(request: &ExportLogsServiceRequest) -> Result<RecordBatch, DecodeError> {
    let mut time = timestamps();
    let mut severity = Int32Builder::new();
    let mut level = StringBuilder::new();
    let mut body = StringBuilder::new();
    let mut trace_id = StringBuilder::new();
    let mut span_id = StringBuilder::new();
    let mut origin_columns = OriginColumns::new();
    for resource_logs in &request.resource_logs {
        for scope_logs in &resource_logs.scope_logs {
            let origin = Origin::new(resource_logs.resource.as_ref(), scope_logs.scope.as_ref());
            for record in &scope_logs.log_records {
                let at = if record.time_unix_nano == 0 {
                    record.observed_time_unix_nano
                } else {
                    record.time_unix_nano
                };
                time.append_value(nanos(at));
                severity.append_value(record.severity_number);
                level.append_option(non_empty(&record.severity_text));
                body.append_option(record.body.as_ref().map(body_text));
                trace_id.append_option(hex_id(&record.trace_id));
                span_id.append_option(hex_id(&record.span_id));
                origin_columns.push(&origin, &record.attributes);
            }
        }
    }
    let mut columns: Vec<ArrayRef> = vec![
        Arc::new(time.finish()),
        Arc::new(severity.finish()),
        Arc::new(level.finish()),
        Arc::new(body.finish()),
        Arc::new(trace_id.finish()),
        Arc::new(span_id.finish()),
    ];
    columns.extend(origin_columns.finish());
    Ok(RecordBatch::try_new(Table::Logs.schema(), columns)?)
}

/// The `blob<N>`, `double<N>` and `index1` columns of `data_points`, and
/// the attribute keys they read.
struct PointColumns {
    /// `index1`.
    index: StringBuilder,
    /// `blob1` onwards.
    blobs: Vec<StringBuilder>,
    /// `double1` onwards.
    doubles: Vec<Float64Builder>,
    /// `blob1` onwards as attribute keys.
    blob_keys: Vec<String>,
    /// `double1` onwards as attribute keys.
    double_keys: Vec<String>,
}

impl PointColumns {
    /// Empty columns.
    fn new() -> Self {
        Self {
            index: StringBuilder::new(),
            blobs: (0..DATA_POINT_COLUMNS)
                .map(|_| StringBuilder::new())
                .collect(),
            doubles: (0..DATA_POINT_COLUMNS)
                .map(|_| Float64Builder::new())
                .collect(),
            blob_keys: (1..=DATA_POINT_COLUMNS)
                .map(|n| format!("blob{n}"))
                .collect(),
            double_keys: (1..=DATA_POINT_COLUMNS)
                .map(|n| format!("double{n}"))
                .collect(),
        }
    }

    /// Appends one point's values; a missing or mistyped one is null.
    fn push(&mut self, attributes: &[KeyValue]) {
        self.index
            .append_option(string_value_attribute(attributes, "index1"));
        for (builder, key) in self.blobs.iter_mut().zip(&self.blob_keys) {
            builder.append_option(string_value_attribute(attributes, key));
        }
        for (builder, key) in self.doubles.iter_mut().zip(&self.double_keys) {
            builder.append_option(number_attribute(attributes, key));
        }
    }

    /// The finished columns, in schema order.
    fn finish(mut self) -> Vec<ArrayRef> {
        let mut columns: Vec<ArrayRef> = vec![Arc::new(self.index.finish())];
        columns.extend(
            self.blobs
                .iter_mut()
                .map(|builder| Arc::new(builder.finish()) as ArrayRef),
        );
        columns.extend(
            self.doubles
                .iter_mut()
                .map(|builder| Arc::new(builder.finish()) as ArrayRef),
        );
        columns
    }
}

/// Rows of `data_points`: the log records named
/// [`bookclerk_plugin_sdk::DATA_POINT_EVENT`] that carry a
/// dataset; any other record is left out.
fn decode_data_points(request: &ExportLogsServiceRequest) -> Result<RecordBatch, DecodeError> {
    let mut time = timestamps();
    let mut dataset = StringBuilder::new();
    let mut points = PointColumns::new();
    let mut interval = UInt32Builder::new();
    let mut origin_columns = OriginColumns::new();
    for resource_logs in &request.resource_logs {
        for scope_logs in &resource_logs.scope_logs {
            let origin = Origin::new(resource_logs.resource.as_ref(), scope_logs.scope.as_ref());
            for record in &scope_logs.log_records {
                if record.event_name != bookclerk_plugin_sdk::DATA_POINT_EVENT {
                    continue;
                }
                let Some(name) = string_attribute(&record.attributes, DATASET_ATTRIBUTE) else {
                    continue;
                };
                let at = if record.time_unix_nano == 0 {
                    record.observed_time_unix_nano
                } else {
                    record.time_unix_nano
                };
                time.append_value(nanos(at));
                dataset.append_value(name);
                points.push(&record.attributes);
                interval.append_value(sample_interval(&record.attributes));
                // The point's own columns hold its values, so only the
                // plugin moves out of the attributes.
                let plugin: Vec<KeyValue> = record
                    .attributes
                    .iter()
                    .filter(|kv| kv.key == PLUGIN_ATTRIBUTE)
                    .take(1)
                    .cloned()
                    .collect();
                origin_columns.push(&origin, &plugin);
            }
        }
    }
    let mut columns: Vec<ArrayRef> = vec![Arc::new(time.finish()), Arc::new(dataset.finish())];
    columns.extend(points.finish());
    columns.push(Arc::new(interval.finish()));
    columns.extend(origin_columns.finish());
    Ok(RecordBatch::try_new(Table::DataPoints.schema(), columns)?)
}

/// How many written points one kept point stands for: its
/// `_sample_interval`, at least 1.
fn sample_interval(attributes: &[KeyValue]) -> u32 {
    attributes
        .iter()
        .find(|kv| kv.key == SAMPLE_INTERVAL_ATTRIBUTE)
        .and_then(|kv| kv.value.as_ref())
        .and_then(|value| match &value.value {
            Some(any_value::Value::IntValue(number)) => u32::try_from(*number).ok(),
            _ => None,
        })
        .unwrap_or(1)
        .max(1)
}

/// The value of attribute `key` when it is a finite double.
fn number_attribute(attributes: &[KeyValue], key: &str) -> Option<f64> {
    attributes
        .iter()
        .find(|kv| kv.key == key)
        .and_then(|kv| kv.value.as_ref())
        .and_then(|value| match &value.value {
            Some(any_value::Value::DoubleValue(number)) if number.is_finite() => Some(*number),
            _ => None,
        })
}

/// Rows of `spans`.
fn decode_spans(request: &ExportTraceServiceRequest) -> Result<RecordBatch, DecodeError> {
    let mut start = timestamps();
    let mut end = timestamps();
    let mut duration = Int64Builder::new();
    let mut trace_id = StringBuilder::new();
    let mut span_id = StringBuilder::new();
    let mut parent = StringBuilder::new();
    let mut name = StringBuilder::new();
    let mut kind = StringBuilder::new();
    let mut status_code = StringBuilder::new();
    let mut status_message = StringBuilder::new();
    let mut origin_columns = OriginColumns::new();
    for resource_spans in &request.resource_spans {
        for scope_spans in &resource_spans.scope_spans {
            let origin = Origin::new(resource_spans.resource.as_ref(), scope_spans.scope.as_ref());
            for record in &scope_spans.spans {
                start.append_value(nanos(record.start_time_unix_nano));
                end.append_value(nanos(record.end_time_unix_nano));
                duration.append_value(nanos(
                    record
                        .end_time_unix_nano
                        .saturating_sub(record.start_time_unix_nano),
                ));
                trace_id.append_value(hex_id(&record.trace_id).unwrap_or_default());
                span_id.append_value(hex_id(&record.span_id).unwrap_or_default());
                parent.append_option(hex_id(&record.parent_span_id));
                name.append_value(&record.name);
                kind.append_value(span_kind(record.kind));
                let status = record.status.as_ref();
                status_code.append_value(status_code_name(status.map_or(0, |s| s.code)));
                status_message.append_option(status.and_then(|s| non_empty(&s.message)));
                origin_columns.push(&origin, &record.attributes);
            }
        }
    }
    let mut columns: Vec<ArrayRef> = vec![
        Arc::new(start.finish()),
        Arc::new(end.finish()),
        Arc::new(duration.finish()),
        Arc::new(trace_id.finish()),
        Arc::new(span_id.finish()),
        Arc::new(parent.finish()),
        Arc::new(name.finish()),
        Arc::new(kind.finish()),
        Arc::new(status_code.finish()),
        Arc::new(status_message.finish()),
    ];
    columns.extend(origin_columns.finish());
    Ok(RecordBatch::try_new(Table::Spans.schema(), columns)?)
}

/// The columns of `metrics` before the origin columns.
struct MetricColumns {
    /// `time`.
    time: TimestampNanosecondBuilder,
    /// `start_time`.
    start_time: TimestampNanosecondBuilder,
    /// `name`.
    name: StringBuilder,
    /// `unit`.
    unit: StringBuilder,
    /// `kind`: gauge, sum, histogram, exponential_histogram or summary.
    kind: StringBuilder,
    /// `value`: a gauge's or sum's value, a histogram's or summary's sum.
    value: Float64Builder,
    /// `count`: a histogram's or summary's count.
    count: UInt64Builder,
    /// `min`.
    min: Float64Builder,
    /// `max`.
    max: Float64Builder,
    /// `monotonic`: whether a sum only grows.
    monotonic: BooleanBuilder,
    /// `temporality`: delta or cumulative, for sums and histograms.
    temporality: StringBuilder,
    /// The origin columns.
    origin: OriginColumns,
}

/// One data point, whatever its kind, as the `metrics` columns hold it.
struct Point<'a> {
    /// `start_time_unix_nano`; zero when unknown.
    start: u64,
    /// `time_unix_nano`.
    time: u64,
    /// The value or sum.
    value: Option<f64>,
    /// The count, for histograms and summaries.
    count: Option<u64>,
    /// The smallest value seen, for histograms.
    min: Option<f64>,
    /// The largest value seen, for histograms.
    max: Option<f64>,
    /// The point's attributes.
    attributes: &'a [KeyValue],
}

/// What every point of one metric shares.
struct Series<'a> {
    /// The metric's name.
    name: &'a str,
    /// The metric's unit.
    unit: &'a str,
    /// The metric's kind.
    kind: &'static str,
    /// Whether a sum only grows; `None` for other kinds.
    monotonic: Option<bool>,
    /// The aggregation temporality, for sums and histograms.
    temporality: Option<&'static str>,
}

impl MetricColumns {
    /// Empty columns.
    fn new() -> Self {
        Self {
            time: timestamps(),
            start_time: timestamps(),
            name: StringBuilder::new(),
            unit: StringBuilder::new(),
            kind: StringBuilder::new(),
            value: Float64Builder::new(),
            count: UInt64Builder::new(),
            min: Float64Builder::new(),
            max: Float64Builder::new(),
            monotonic: BooleanBuilder::new(),
            temporality: StringBuilder::new(),
            origin: OriginColumns::new(),
        }
    }

    /// Appends one data point.
    fn push(&mut self, series: &Series<'_>, origin: &Origin, point: &Point<'_>) {
        self.time.append_value(nanos(point.time));
        self.start_time
            .append_option((point.start != 0).then(|| nanos(point.start)));
        self.name.append_value(series.name);
        self.unit.append_option(non_empty(series.unit));
        self.kind.append_value(series.kind);
        self.value.append_option(point.value);
        self.count.append_option(point.count);
        self.min.append_option(point.min);
        self.max.append_option(point.max);
        self.monotonic.append_option(series.monotonic);
        self.temporality.append_option(series.temporality);
        self.origin.push(origin, point.attributes);
    }

    /// The finished batch.
    fn finish(mut self) -> Result<RecordBatch, DecodeError> {
        let mut columns: Vec<ArrayRef> = vec![
            Arc::new(self.time.finish()),
            Arc::new(self.start_time.finish()),
            Arc::new(self.name.finish()),
            Arc::new(self.unit.finish()),
            Arc::new(self.kind.finish()),
            Arc::new(self.value.finish()),
            Arc::new(self.count.finish()),
            Arc::new(self.min.finish()),
            Arc::new(self.max.finish()),
            Arc::new(self.monotonic.finish()),
            Arc::new(self.temporality.finish()),
        ];
        columns.extend(self.origin.finish());
        Ok(RecordBatch::try_new(Table::Metrics.schema(), columns)?)
    }
}

/// Rows of `metrics`, one per data point.
fn decode_metrics(request: &ExportMetricsServiceRequest) -> Result<RecordBatch, DecodeError> {
    let mut columns = MetricColumns::new();
    for resource_metrics in &request.resource_metrics {
        for scope_metrics in &resource_metrics.scope_metrics {
            let origin = Origin::new(
                resource_metrics.resource.as_ref(),
                scope_metrics.scope.as_ref(),
            );
            for metric in &scope_metrics.metrics {
                push_metric(&mut columns, &origin, metric);
            }
        }
    }
    columns.finish()
}

/// Appends every data point of one metric.
fn push_metric(
    columns: &mut MetricColumns,
    origin: &Origin,
    metric: &opentelemetry_proto::tonic::metrics::v1::Metric,
) {
    let series = |kind, monotonic, temporality| Series {
        name: &metric.name,
        unit: &metric.unit,
        kind,
        monotonic,
        temporality,
    };
    match &metric.data {
        Some(metric::Data::Gauge(gauge)) => {
            let series = series("gauge", None, None);
            for point in &gauge.data_points {
                columns.push(&series, origin, &number_point(point));
            }
        }
        Some(metric::Data::Sum(sum)) => {
            let series = series(
                "sum",
                Some(sum.is_monotonic),
                temporality(sum.aggregation_temporality),
            );
            for point in &sum.data_points {
                columns.push(&series, origin, &number_point(point));
            }
        }
        Some(metric::Data::Histogram(histogram)) => {
            let series = series(
                "histogram",
                None,
                temporality(histogram.aggregation_temporality),
            );
            for point in &histogram.data_points {
                let row = Point {
                    start: point.start_time_unix_nano,
                    time: point.time_unix_nano,
                    value: point.sum,
                    count: Some(point.count),
                    min: point.min,
                    max: point.max,
                    attributes: &point.attributes,
                };
                columns.push(&series, origin, &row);
            }
        }
        Some(metric::Data::ExponentialHistogram(histogram)) => {
            let series = series(
                "exponential_histogram",
                None,
                temporality(histogram.aggregation_temporality),
            );
            for point in &histogram.data_points {
                let row = Point {
                    start: point.start_time_unix_nano,
                    time: point.time_unix_nano,
                    value: point.sum,
                    count: Some(point.count),
                    min: point.min,
                    max: point.max,
                    attributes: &point.attributes,
                };
                columns.push(&series, origin, &row);
            }
        }
        Some(metric::Data::Summary(summary)) => {
            let series = series("summary", None, None);
            for point in &summary.data_points {
                let row = Point {
                    start: point.start_time_unix_nano,
                    time: point.time_unix_nano,
                    value: Some(point.sum),
                    count: Some(point.count),
                    min: None,
                    max: None,
                    attributes: &point.attributes,
                };
                columns.push(&series, origin, &row);
            }
        }
        None => {}
    }
}

/// A gauge or sum point as a row.
fn number_point(point: &opentelemetry_proto::tonic::metrics::v1::NumberDataPoint) -> Point<'_> {
    let value = match point.value {
        Some(number_data_point::Value::AsDouble(value)) => Some(value),
        // Integer metrics past 2^53 lose precision as doubles; the column
        // is one type for every metric.
        #[allow(clippy::cast_precision_loss)]
        Some(number_data_point::Value::AsInt(value)) => Some(value as f64),
        None => None,
    };
    Point {
        start: point.start_time_unix_nano,
        time: point.time_unix_nano,
        value,
        count: None,
        min: None,
        max: None,
        attributes: &point.attributes,
    }
}

/// The aggregation temporality's name; `None` when unspecified.
fn temporality(value: i32) -> Option<&'static str> {
    match value {
        1 => Some("delta"),
        2 => Some("cumulative"),
        _ => None,
    }
}

/// A span kind's name, lower case as OTel spells it in queries.
fn span_kind(value: i32) -> &'static str {
    match span::SpanKind::try_from(value) {
        Ok(span::SpanKind::Internal) => "internal",
        Ok(span::SpanKind::Server) => "server",
        Ok(span::SpanKind::Client) => "client",
        Ok(span::SpanKind::Producer) => "producer",
        Ok(span::SpanKind::Consumer) => "consumer",
        Ok(span::SpanKind::Unspecified) | Err(_) => "unspecified",
    }
}

/// A span status code's name.
fn status_code_name(value: i32) -> &'static str {
    match status::StatusCode::try_from(value) {
        Ok(status::StatusCode::Ok) => "ok",
        Ok(status::StatusCode::Error) => "error",
        Ok(status::StatusCode::Unset) | Err(_) => "unset",
    }
}

/// `text`, or `None` when it is empty.
fn non_empty(text: &str) -> Option<&str> {
    (!text.is_empty()).then_some(text)
}

/// A trace or span id as lower-case hex; `None` when empty or all zero.
fn hex_id(bytes: &[u8]) -> Option<String> {
    if bytes.iter().all(|b| *b == 0) {
        return None;
    }
    Some(hex(bytes))
}

/// Bytes as lower-case hex.
fn hex(bytes: &[u8]) -> String {
    /// The hex digits.
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

/// The string value of attribute `key`, when it is a non-empty string.
fn string_attribute(attributes: &[KeyValue], key: &str) -> Option<String> {
    attributes
        .iter()
        .find(|kv| kv.key == key)
        .and_then(|kv| kv.value.as_ref())
        .and_then(|value| match &value.value {
            Some(any_value::Value::StringValue(text)) if !text.is_empty() => Some(text.clone()),
            _ => None,
        })
}

/// A string attribute's value as written, empty strings included.
///
/// Data point indexes and blobs keep what the plugin wrote, so an empty
/// blob reads back as `''` rather than null; only a missing or
/// non-string attribute is null.
fn string_value_attribute(attributes: &[KeyValue], key: &str) -> Option<String> {
    attributes
        .iter()
        .find(|kv| kv.key == key)
        .and_then(|kv| kv.value.as_ref())
        .and_then(|value| match &value.value {
            Some(any_value::Value::StringValue(text)) => Some(text.clone()),
            _ => None,
        })
}

/// A log body as text: a string as it is, anything else as JSON.
fn body_text(body: &AnyValue) -> String {
    match &body.value {
        Some(any_value::Value::StringValue(text)) => text.clone(),
        _ => any_json(body).to_string(),
    }
}

/// Attributes as one JSON object, leaving out `skip`.
fn attributes_json(attributes: &[KeyValue], skip: &str) -> String {
    let mut map = Map::new();
    for kv in attributes {
        if kv.key == skip {
            continue;
        }
        let value = kv.value.as_ref().map_or(Value::Null, any_json);
        map.insert(kv.key.clone(), value);
    }
    Value::Object(map).to_string()
}

/// An attribute value as JSON: bytes as hex, non-finite doubles as text.
fn any_json(value: &AnyValue) -> Value {
    match &value.value {
        Some(any_value::Value::StringValue(text)) => Value::String(text.clone()),
        Some(any_value::Value::BoolValue(flag)) => Value::Bool(*flag),
        Some(any_value::Value::IntValue(number)) => Value::from(*number),
        Some(any_value::Value::DoubleValue(number)) => serde_json::Number::from_f64(*number)
            .map_or_else(|| Value::String(number.to_string()), Value::Number),
        Some(any_value::Value::ArrayValue(array)) => {
            Value::Array(array.values.iter().map(any_json).collect())
        }
        Some(any_value::Value::KvlistValue(list)) => {
            let mut map = Map::new();
            for kv in &list.values {
                map.insert(
                    kv.key.clone(),
                    kv.value.as_ref().map_or(Value::Null, any_json),
                );
            }
            Value::Object(map)
        }
        Some(any_value::Value::BytesValue(bytes)) => Value::String(hex(bytes)),
        Some(any_value::Value::StringValueStrindex(_)) | None => Value::Null,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use datafusion::arrow::array::{Array, AsArray};
    use datafusion::arrow::datatypes::{Float64Type, TimestampNanosecondType};
    use opentelemetry_proto::tonic::common::v1::{ArrayValue, KeyValueList};
    use opentelemetry_proto::tonic::logs::v1::{LogRecord, ResourceLogs, ScopeLogs};
    use opentelemetry_proto::tonic::metrics::v1::{
        Gauge, Histogram, HistogramDataPoint, Metric, NumberDataPoint, ResourceMetrics,
        ScopeMetrics, Sum, Summary, SummaryDataPoint,
    };
    use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span, Status};

    /// A string attribute.
    pub(crate) fn kv(key: &str, value: &str) -> KeyValue {
        KeyValue {
            key: key.into(),
            value: Some(AnyValue {
                value: Some(any_value::Value::StringValue(value.into())),
            }),
            ..KeyValue::default()
        }
    }

    /// The resource the host sends.
    pub(crate) fn resource() -> Option<Resource> {
        Some(Resource {
            attributes: vec![
                kv("service.name", "bookclerk"),
                kv(NODE_ATTRIBUTE, "node-1"),
            ],
            ..Resource::default()
        })
    }

    /// An export request with one log record per `(time, body)`.
    pub(crate) fn logs_request(records: &[(u64, &str)]) -> Vec<u8> {
        let log_records = records
            .iter()
            .map(|(time, body)| LogRecord {
                time_unix_nano: *time,
                severity_number: 9,
                severity_text: "INFO".into(),
                body: Some(AnyValue {
                    value: Some(any_value::Value::StringValue((*body).into())),
                }),
                attributes: vec![kv(PLUGIN_ATTRIBUTE, "audible"), kv("job", "scan")],
                trace_id: vec![0xab; 16],
                span_id: vec![0; 8],
                ..LogRecord::default()
            })
            .collect();
        ExportLogsServiceRequest {
            resource_logs: vec![ResourceLogs {
                resource: resource(),
                scope_logs: vec![ScopeLogs {
                    scope: Some(InstrumentationScope {
                        name: "bookclerk_library".into(),
                        ..InstrumentationScope::default()
                    }),
                    log_records,
                    ..ScopeLogs::default()
                }],
                ..ResourceLogs::default()
            }],
        }
        .encode_to_vec()
    }

    /// A double attribute.
    fn double_kv(key: &str, value: f64) -> KeyValue {
        KeyValue {
            key: key.into(),
            value: Some(AnyValue {
                value: Some(any_value::Value::DoubleValue(value)),
            }),
            ..KeyValue::default()
        }
    }

    /// A data point batch as the host sends it: one record per
    /// `(time, store, bytes, sample interval)` in dataset `downloads`, plus
    /// an ordinary log record and a point with no dataset, both left out.
    pub(crate) fn data_points_request(points: &[(u64, &str, f64, i64)]) -> Vec<u8> {
        let mut log_records: Vec<LogRecord> = points
            .iter()
            .map(|(time, store, bytes, interval)| LogRecord {
                time_unix_nano: *time,
                event_name: bookclerk_plugin_sdk::DATA_POINT_EVENT.into(),
                attributes: vec![
                    kv(PLUGIN_ATTRIBUTE, "pk-libro"),
                    kv(DATASET_ATTRIBUTE, "downloads"),
                    kv("index1", "acct-1"),
                    kv("blob1", store),
                    double_kv("double1", *bytes),
                    double_kv("double2", f64::NAN),
                    KeyValue {
                        key: SAMPLE_INTERVAL_ATTRIBUTE.into(),
                        value: Some(AnyValue {
                            value: Some(any_value::Value::IntValue(*interval)),
                        }),
                        ..KeyValue::default()
                    },
                ],
                ..LogRecord::default()
            })
            .collect();
        log_records.push(LogRecord {
            time_unix_nano: 1,
            attributes: vec![kv(DATASET_ATTRIBUTE, "downloads")],
            ..LogRecord::default()
        });
        log_records.push(LogRecord {
            time_unix_nano: 1,
            event_name: bookclerk_plugin_sdk::DATA_POINT_EVENT.into(),
            ..LogRecord::default()
        });
        ExportLogsServiceRequest {
            resource_logs: vec![ResourceLogs {
                resource: resource(),
                scope_logs: vec![ScopeLogs {
                    scope: Some(InstrumentationScope {
                        name: "libro".into(),
                        ..InstrumentationScope::default()
                    }),
                    log_records,
                    ..ScopeLogs::default()
                }],
                ..ResourceLogs::default()
            }],
        }
        .encode_to_vec()
    }

    #[test]
    fn data_points_keep_their_columns_and_leave_other_records_out() {
        let batch = decode(
            Table::DataPoints,
            &data_points_request(&[
                (5, "libro", 1024.0, 4),
                (0, "chirp", 2.0, -3),
                (6, "", 1.0, 1),
            ]),
        )
        .expect("decode");
        assert_eq!(batch.num_rows(), 3);
        let column = |name: &str| batch.column_by_name(name).expect(name).clone();
        assert_eq!(column("dataset").as_string::<i32>().value(0), "downloads");
        assert_eq!(column("index1").as_string::<i32>().value(1), "acct-1");
        assert_eq!(column("blob1").as_string::<i32>().value(1), "chirp");
        assert!(column("blob2").is_null(0));
        // An empty blob stays the empty string the plugin wrote.
        assert!(!column("blob1").is_null(2));
        assert_eq!(column("blob1").as_string::<i32>().value(2), "");
        assert_eq!(
            column("double1").as_primitive::<Float64Type>().value(0),
            1024.0
        );
        assert!(column("double2").is_null(0), "a NaN is no value");
        let intervals = column("_sample_interval");
        let intervals = intervals.as_primitive::<datafusion::arrow::datatypes::UInt32Type>();
        assert_eq!((intervals.value(0), intervals.value(1)), (4, 1));
        assert_eq!(column("plugin").as_string::<i32>().value(0), "pk-libro");
        assert_eq!(column("scope").as_string::<i32>().value(0), "libro");
        assert_eq!(column("attributes").as_string::<i32>().value(0), "{}");
        let times = column("time");
        let times = times.as_primitive::<TimestampNanosecondType>();
        assert_eq!(times.value(0), 5);
    }

    /// An export request with one span starting at `start`.
    pub(crate) fn spans_request(start: u64, trace: u8) -> Vec<u8> {
        ExportTraceServiceRequest {
            resource_spans: vec![ResourceSpans {
                resource: resource(),
                scope_spans: vec![ScopeSpans {
                    spans: vec![Span {
                        trace_id: vec![trace; 16],
                        span_id: vec![1; 8],
                        parent_span_id: Vec::new(),
                        name: "scan".into(),
                        kind: 2,
                        start_time_unix_nano: start,
                        end_time_unix_nano: start + 1_500,
                        status: Some(Status {
                            message: "boom".into(),
                            code: 2,
                        }),
                        ..Span::default()
                    }],
                    ..ScopeSpans::default()
                }],
                ..ResourceSpans::default()
            }],
        }
        .encode_to_vec()
    }

    /// An export request with one metric of every kind at `time`.
    pub(crate) fn metrics_request(time: u64) -> Vec<u8> {
        let number = |value| NumberDataPoint {
            time_unix_nano: time,
            start_time_unix_nano: time - 10,
            value: Some(value),
            attributes: vec![kv("route", "/api")],
            ..NumberDataPoint::default()
        };
        let metrics = vec![
            Metric {
                name: "gauge".into(),
                unit: "By".into(),
                data: Some(metric::Data::Gauge(Gauge {
                    data_points: vec![number(number_data_point::Value::AsDouble(1.5))],
                })),
                ..Metric::default()
            },
            Metric {
                name: "requests".into(),
                data: Some(metric::Data::Sum(Sum {
                    data_points: vec![number(number_data_point::Value::AsInt(7))],
                    aggregation_temporality: 1,
                    is_monotonic: true,
                })),
                ..Metric::default()
            },
            Metric {
                name: "latency".into(),
                unit: "ms".into(),
                data: Some(metric::Data::Histogram(Histogram {
                    data_points: vec![HistogramDataPoint {
                        time_unix_nano: time,
                        count: 3,
                        sum: Some(30.0),
                        min: Some(5.0),
                        max: Some(15.0),
                        ..HistogramDataPoint::default()
                    }],
                    aggregation_temporality: 2,
                })),
                ..Metric::default()
            },
            Metric {
                name: "quantiles".into(),
                data: Some(metric::Data::Summary(Summary {
                    data_points: vec![SummaryDataPoint {
                        time_unix_nano: time,
                        count: 2,
                        sum: 4.0,
                        ..SummaryDataPoint::default()
                    }],
                })),
                ..Metric::default()
            },
            Metric {
                name: "empty".into(),
                data: None,
                ..Metric::default()
            },
        ];
        ExportMetricsServiceRequest {
            resource_metrics: vec![ResourceMetrics {
                resource: resource(),
                scope_metrics: vec![ScopeMetrics {
                    metrics,
                    ..ScopeMetrics::default()
                }],
                ..ResourceMetrics::default()
            }],
        }
        .encode_to_vec()
    }

    /// Column `name` of `batch` as strings.
    fn strings(batch: &RecordBatch, name: &str) -> Vec<Option<String>> {
        let column = batch.column_by_name(name).expect("column");
        let column = column.as_string::<i32>();
        (0..column.len())
            .map(|i| (!column.is_null(i)).then(|| column.value(i).to_string()))
            .collect()
    }

    #[test]
    fn logs_flatten_resource_scope_and_attributes() {
        let batch =
            decode(Table::Logs, &logs_request(&[(5, "hello"), (0, "observed")])).expect("decode");
        assert_eq!(batch.num_rows(), 2);
        let time = batch
            .column_by_name("time")
            .expect("time")
            .as_primitive::<TimestampNanosecondType>();
        assert_eq!(time.value(0), 5);
        assert_eq!(strings(&batch, "body")[0].as_deref(), Some("hello"));
        assert_eq!(strings(&batch, "level")[0].as_deref(), Some("INFO"));
        assert_eq!(strings(&batch, "service")[0].as_deref(), Some("bookclerk"));
        assert_eq!(strings(&batch, "node")[0].as_deref(), Some("node-1"));
        assert_eq!(strings(&batch, "plugin")[0].as_deref(), Some("audible"));
        assert_eq!(
            strings(&batch, "scope")[0].as_deref(),
            Some("bookclerk_library")
        );
        assert_eq!(
            strings(&batch, "attributes")[0].as_deref(),
            Some(r#"{"job":"scan"}"#)
        );
        assert_eq!(
            strings(&batch, "trace_id")[0].as_deref(),
            Some(&*"ab".repeat(16))
        );
        assert_eq!(strings(&batch, "span_id")[0], None);
    }

    #[test]
    fn spans_carry_duration_kind_and_status() {
        let batch = decode(Table::Spans, &spans_request(1_000, 7)).expect("decode");
        assert_eq!(batch.num_rows(), 1);
        let duration = batch
            .column_by_name("duration_ns")
            .expect("duration")
            .as_primitive::<datafusion::arrow::datatypes::Int64Type>();
        assert_eq!(duration.value(0), 1_500);
        assert_eq!(strings(&batch, "kind")[0].as_deref(), Some("server"));
        assert_eq!(strings(&batch, "status_code")[0].as_deref(), Some("error"));
        assert_eq!(
            strings(&batch, "status_message")[0].as_deref(),
            Some("boom")
        );
        assert_eq!(strings(&batch, "parent_span_id")[0], None);
        assert_eq!(
            strings(&batch, "trace_id")[0].as_deref(),
            Some(&*"07".repeat(16))
        );
    }

    #[test]
    fn metrics_hold_one_row_per_point_of_every_kind() {
        let batch = decode(Table::Metrics, &metrics_request(100)).expect("decode");
        assert_eq!(batch.num_rows(), 4);
        assert_eq!(
            strings(&batch, "kind"),
            ["gauge", "sum", "histogram", "summary"].map(|k| Some(k.to_string()))
        );
        let value = batch
            .column_by_name("value")
            .expect("value")
            .as_primitive::<Float64Type>();
        assert_eq!(value.values(), &[1.5, 7.0, 30.0, 4.0]);
        assert_eq!(
            strings(&batch, "temporality"),
            [None, Some("delta".into()), Some("cumulative".into()), None]
        );
        let start = batch
            .column_by_name("start_time")
            .expect("start")
            .as_primitive::<TimestampNanosecondType>();
        assert_eq!(start.value(0), 90);
        assert!(start.is_null(2));
    }

    #[test]
    fn a_body_that_is_not_its_request_is_refused() {
        let err = decode(Table::Logs, b"\xff\xff\xff").expect_err("garbage");
        assert!(err.to_string().contains("not an OTLP export request"));
    }

    #[test]
    fn attribute_values_render_as_json() {
        let value = AnyValue {
            value: Some(any_value::Value::KvlistValue(KeyValueList {
                values: vec![
                    KeyValue {
                        key: "list".into(),
                        value: Some(AnyValue {
                            value: Some(any_value::Value::ArrayValue(ArrayValue {
                                values: vec![
                                    AnyValue {
                                        value: Some(any_value::Value::IntValue(1)),
                                    },
                                    AnyValue {
                                        value: Some(any_value::Value::BoolValue(true)),
                                    },
                                    AnyValue {
                                        value: Some(any_value::Value::DoubleValue(f64::NAN)),
                                    },
                                    AnyValue {
                                        value: Some(any_value::Value::DoubleValue(0.5)),
                                    },
                                ],
                            })),
                        }),
                        ..KeyValue::default()
                    },
                    KeyValue {
                        key: "bytes".into(),
                        value: Some(AnyValue {
                            value: Some(any_value::Value::BytesValue(vec![0x0f, 0xa0])),
                        }),
                        ..KeyValue::default()
                    },
                    KeyValue {
                        key: "none".into(),
                        value: None,
                        ..KeyValue::default()
                    },
                ],
            })),
        };
        assert_eq!(
            body_text(&value),
            r#"{"bytes":"0fa0","list":[1,true,"NaN",0.5],"none":null}"#
        );
        assert_eq!(span_kind(99), "unspecified");
        assert_eq!(status_code_name(1), "ok");
        assert_eq!(temporality(0), None);
        assert_eq!(nanos(u64::MAX), i64::MAX);
    }
}
