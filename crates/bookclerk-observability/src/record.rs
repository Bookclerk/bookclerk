//! OTLP records built from what the tap copies: log records from tracing
//! events, spans from the OpenTelemetry SDK, and invocation logs from the
//! spans that end a unit of work.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bookclerk_config::telemetry_tap::{TapDataPoint, TapDataset, TapLog};
use opentelemetry_proto::tonic::common::v1::{any_value, AnyValue, KeyValue};
use opentelemetry_proto::tonic::logs::v1::{LogRecord, SeverityNumber};
use opentelemetry_proto::tonic::trace::v1::Span;
use opentelemetry_sdk::trace::SpanData;
use tracing::Level;

use crate::settings::Redaction;

/// Attribute naming the plugin a record came from (the plugin key).
pub const PLUGIN_ATTRIBUTE: &str = "bookclerk.plugin";

/// Attribute naming the dataset a data point belongs to.
pub const DATASET_ATTRIBUTE: &str = "bookclerk.dataset";

/// Attribute carrying how many written points a kept one stands for.
pub const SAMPLE_INTERVAL_ATTRIBUTE: &str = "_sample_interval";

/// Scope of invocation logs.
pub const INVOCATION_SCOPE: &str = "bookclerk::invocation";

/// Scope of spans (every span comes through one tracing bridge).
pub const SPAN_SCOPE: &str = "bookclerk";

/// One log record with the instrumentation scope it is filed under.
#[derive(Debug, Clone, PartialEq)]
pub struct ScopedLog {
    /// Instrumentation scope: the tracing target.
    pub scope: String,
    /// The OTLP record.
    pub record: LogRecord,
}

pub use bookclerk_config::invocation::{attribute, status_code, InvocationKind, Outcome};

/// OTel severity number of a `tracing` level.
#[must_use]
pub fn severity(level: Level) -> SeverityNumber {
    match level {
        Level::TRACE => SeverityNumber::Trace,
        Level::DEBUG => SeverityNumber::Debug,
        Level::INFO => SeverityNumber::Info,
        Level::WARN => SeverityNumber::Warn,
        Level::ERROR => SeverityNumber::Error,
    }
}

/// The OTLP log record for one tapped event, at `redaction`.
///
/// The tap already removed secrets; [`Redaction::Reports`] also hides
/// titles, paths and account ids as diagnostics reports do.
#[must_use]
pub fn log_record(log: &TapLog, redaction: Redaction) -> ScopedLog {
    let mut attributes: Vec<KeyValue> = log
        .fields
        .iter()
        .map(|(key, value)| string_kv(key, &redact(redaction, key, value)))
        .collect();
    if let Some(plugin) = &log.plugin {
        attributes.push(string_kv(PLUGIN_ATTRIBUTE, plugin));
    }
    let severity = severity(log.level);
    ScopedLog {
        scope: log.target.clone(),
        record: LogRecord {
            time_unix_nano: log.time_unix_nano,
            observed_time_unix_nano: log.time_unix_nano,
            severity_number: severity as i32,
            severity_text: log.level.as_str().to_string(),
            body: Some(string_value(&redact(redaction, "message", &log.message))),
            attributes,
            dropped_attributes_count: 0,
            flags: u32::from(log.trace_id.is_some()),
            trace_id: log.trace_id.map(|id| id.to_vec()).unwrap_or_default(),
            span_id: log.span_id.map(|id| id.to_vec()).unwrap_or_default(),
            event_name: String::new(),
        },
    }
}

/// One custom data point as a log record for a local store: an event named
/// [`bookclerk_plugin_abi::observability::DATA_POINT_EVENT`] filed under the
/// plugin's id, with the dataset, `index1`, `blob1` onwards (as the plugin
/// wrote them, a null blob left out), `double1` onwards and
/// `_sample_interval` as attributes.
///
/// # Arguments
///
/// * `dataset` - The dataset the point belongs to.
/// * `point` - The point, its text already at the secrets level.
/// * `redaction` - The store's redaction level.
#[must_use]
pub fn data_point_record(
    dataset: &TapDataset,
    point: &TapDataPoint,
    redaction: Redaction,
) -> ScopedLog {
    let mut attributes = vec![
        string_kv(PLUGIN_ATTRIBUTE, &dataset.plugin_key),
        string_kv(DATASET_ATTRIBUTE, &dataset.dataset),
    ];
    if let Some(index) = &point.index {
        attributes.push(string_kv("index1", &redact(redaction, "index1", index)));
    }
    for (position, blob) in point.blobs.iter().enumerate() {
        if let Some(text) = blob {
            let key = format!("blob{}", position + 1);
            // Reports redaction reads the name the plugin declared (a
            // `title` blob is hidden as a title), as the metrics do.
            let name = dataset.blobs.get(position).unwrap_or(&key);
            let value = redact(redaction, name, text);
            attributes.push(string_kv(&key, &value));
        }
    }
    for (position, value) in point.doubles.iter().enumerate() {
        attributes.push(KeyValue {
            key_strindex: 0,
            key: format!("double{}", position + 1),
            value: Some(AnyValue {
                value: Some(any_value::Value::DoubleValue(*value)),
            }),
        });
    }
    attributes.push(KeyValue {
        key_strindex: 0,
        key: SAMPLE_INTERVAL_ATTRIBUTE.to_string(),
        value: Some(AnyValue {
            value: Some(any_value::Value::IntValue(i64::from(point.sample_interval))),
        }),
    });
    ScopedLog {
        scope: dataset.plugin_id.clone(),
        record: LogRecord {
            time_unix_nano: point.time_unix_nano,
            observed_time_unix_nano: point.time_unix_nano,
            severity_number: SeverityNumber::Unspecified as i32,
            severity_text: String::new(),
            body: None,
            attributes,
            dropped_attributes_count: 0,
            flags: 0,
            trace_id: Vec::new(),
            span_id: Vec::new(),
            event_name: bookclerk_plugin_abi::observability::DATA_POINT_EVENT.to_string(),
        },
    }
}

/// The OTLP span for one finished span, at `redaction`.
#[must_use]
pub fn span(data: SpanData, redaction: Redaction) -> Span {
    let mut span = Span::from(data);
    if redaction == Redaction::Reports {
        for kv in &mut span.attributes {
            reports_redact(kv);
        }
        for event in &mut span.events {
            for kv in &mut event.attributes {
                reports_redact(kv);
            }
        }
    }
    span
}

/// The invocation log for a span that ends a unit of work, or `None` for
/// any other span.
///
/// Its body names the work (`GET /api/library/works`, `job library.scan`,
/// `plugin.call storefront`), and its attributes carry the kind, outcome,
/// duration and, for web requests, the status.
#[must_use]
pub fn invocation_log(data: &SpanData, redaction: Redaction) -> Option<ScopedLog> {
    let kind = InvocationKind::of_span(&data.name)?;
    let outcome = Outcome::of_span(data);
    let duration = data
        .end_time
        .duration_since(data.start_time)
        .unwrap_or_default();
    let body = match kind {
        InvocationKind::Request => format!(
            "{} {}",
            attribute(data, "method").as_deref().unwrap_or("?"),
            attribute(data, "route").as_deref().unwrap_or("?"),
        ),
        InvocationKind::Job => format!(
            "job {}",
            attribute(data, "job_kind").as_deref().unwrap_or("?")
        ),
        InvocationKind::Event => format!(
            "event {}",
            attribute(data, "event_type")
                .or_else(|| attribute(data, "event_id"))
                .as_deref()
                .unwrap_or("?")
        ),
        InvocationKind::Scheduled => format!(
            "scheduled {}",
            attribute(data, "service").as_deref().unwrap_or(&data.name)
        ),
        InvocationKind::PluginCall => format!(
            "plugin.call {}",
            attribute(data, "method").as_deref().unwrap_or("?")
        ),
    };
    let mut attributes = vec![
        string_kv("kind", kind.as_str()),
        string_kv("outcome", outcome.as_str()),
        KeyValue {
            key_strindex: 0,
            key: "duration_ms".into(),
            value: Some(AnyValue {
                value: Some(any_value::Value::DoubleValue(
                    duration.as_secs_f64() * 1000.0,
                )),
            }),
        },
    ];
    if let Some(code) = status_code(data) {
        attributes.push(KeyValue {
            key_strindex: 0,
            key: "status".into(),
            value: Some(AnyValue {
                value: Some(any_value::Value::IntValue(i64::from(code))),
            }),
        });
    }
    if let Some(plugin) = attribute(data, "plugin") {
        attributes.push(string_kv(PLUGIN_ATTRIBUTE, &plugin));
    }
    let level = if outcome == Outcome::Ok {
        Level::INFO
    } else {
        Level::WARN
    };
    let time = nanos(data.end_time);
    Some(ScopedLog {
        scope: INVOCATION_SCOPE.to_string(),
        record: LogRecord {
            time_unix_nano: time,
            observed_time_unix_nano: time,
            severity_number: severity(level) as i32,
            severity_text: level.as_str().to_string(),
            body: Some(string_value(&redact(redaction, "message", &body))),
            attributes,
            dropped_attributes_count: 0,
            flags: 1,
            trace_id: data.span_context.trace_id().to_bytes().to_vec(),
            span_id: data.span_context.span_id().to_bytes().to_vec(),
            event_name: "invocation".into(),
        },
    })
}

/// Nanoseconds since the Unix epoch (0 before it).
#[must_use]
pub fn nanos(time: SystemTime) -> u64 {
    let since = time.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    u64::try_from(since.as_nanos()).unwrap_or(u64::MAX)
}

/// A string attribute.
#[must_use]
pub fn string_kv(key: &str, value: &str) -> KeyValue {
    KeyValue {
        key_strindex: 0,
        key: key.to_string(),
        value: Some(string_value(value)),
    }
}

/// A string `AnyValue`.
fn string_value(value: &str) -> AnyValue {
    AnyValue {
        value: Some(any_value::Value::StringValue(value.to_string())),
    }
}

/// `value` of field `key` at `redaction` (the tap already applied the
/// secrets level).
pub(crate) fn redact(redaction: Redaction, key: &str, value: &str) -> String {
    match redaction {
        Redaction::Secrets => value.to_string(),
        Redaction::Reports => bookclerk_config::sanitize_for_remote_upload(key, value),
    }
}

/// Applies the reports level to one span attribute's string value.
fn reports_redact(kv: &mut KeyValue) {
    if let Some(AnyValue {
        value: Some(any_value::Value::StringValue(text)),
    }) = &mut kv.value
    {
        *text = bookclerk_config::sanitize_for_remote_upload(&kv.key, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opentelemetry::trace::Status;

    /// A tapped log line.
    fn tapped() -> TapLog {
        TapLog {
            time_unix_nano: 7,
            level: Level::WARN,
            target: "bookclerk_library::jobs".into(),
            message: "copied /home/patron/books/Dune.m4b".into(),
            fields: vec![
                ("title".into(), "Dune".into()),
                ("count".into(), "3".into()),
            ],
            trace_id: Some([1; 16]),
            span_id: Some([2; 8]),
            plugin: Some("libro".into()),
        }
    }

    #[test]
    fn a_data_point_blob_is_redacted_under_its_declared_name() {
        let dataset = TapDataset {
            plugin_id: "libro".into(),
            plugin_key: "pk-libro".into(),
            dataset: "downloads".into(),
            blobs: vec!["title".into()],
            doubles: Vec::new(),
        };
        let point = TapDataPoint {
            time_unix_nano: 1,
            blobs: vec![Some("Dune".into()), Some("m4b".into())],
            doubles: Vec::new(),
            index: None,
            sample_interval: 1,
        };
        let value = |redaction, key: &str| {
            let record = data_point_record(&dataset, &point, redaction);
            record
                .record
                .attributes
                .iter()
                .find(|kv| kv.key == key)
                .and_then(|kv| kv.value.as_ref())
                .and_then(|v| match &v.value {
                    Some(any_value::Value::StringValue(text)) => Some(text.clone()),
                    _ => None,
                })
        };
        assert_eq!(value(Redaction::Secrets, "blob1").as_deref(), Some("Dune"));
        // A `title` blob is hidden as a title, though it is stored as `blob1`.
        let hidden = value(Redaction::Reports, "blob1").expect("blob1");
        assert_ne!(hidden, "Dune");
        assert_eq!(
            hidden,
            bookclerk_config::sanitize_for_remote_upload("title", "Dune")
        );
        // A blob past the declared names keeps its positional name.
        assert_eq!(
            value(Redaction::Reports, "blob2"),
            Some(bookclerk_config::sanitize_for_remote_upload("blob2", "m4b"))
        );
    }

    #[test]
    fn a_log_keeps_titles_and_paths_at_the_secrets_level() {
        let log = log_record(&tapped(), Redaction::Secrets);
        assert_eq!(log.scope, "bookclerk_library::jobs");
        assert_eq!(log.record.severity_number, SeverityNumber::Warn as i32);
        assert_eq!(log.record.trace_id, vec![1; 16]);
        assert_eq!(log.record.flags, 1);
        assert_eq!(
            log.record.body,
            Some(string_value("copied /home/patron/books/Dune.m4b"))
        );
        assert!(log.record.attributes.contains(&string_kv("title", "Dune")));
        assert!(log
            .record
            .attributes
            .contains(&string_kv(PLUGIN_ATTRIBUTE, "libro")));
    }

    #[test]
    fn the_reports_level_hides_titles_and_paths() {
        let log = log_record(&tapped(), Redaction::Reports);
        assert!(!log.record.attributes.contains(&string_kv("title", "Dune")));
        assert!(log.record.attributes.contains(&string_kv("count", "3")));
        let Some(AnyValue {
            value: Some(any_value::Value::StringValue(body)),
        }) = log.record.body
        else {
            panic!("a string body");
        };
        assert!(!body.contains("/home/patron"), "{body}");
    }

    #[test]
    fn units_of_work_are_named_by_their_span() {
        assert_eq!(
            InvocationKind::of_span("http.request"),
            Some(InvocationKind::Request)
        );
        assert_eq!(
            InvocationKind::of_span("plugin.call"),
            Some(InvocationKind::PluginCall)
        );
        assert_eq!(InvocationKind::of_span("db.batch"), None);
    }

    use crate::metrics::tests::finished;
    use opentelemetry::trace::Event;
    use opentelemetry::KeyValue as OtelKeyValue;

    /// The string value of attribute `key` of an OTLP log record.
    fn log_attribute(log: &ScopedLog, key: &str) -> Option<any_value::Value> {
        log.record
            .attributes
            .iter()
            .find(|kv| kv.key == key)
            .and_then(|kv| kv.value.clone())
            .and_then(|v| v.value)
    }

    /// The body of an OTLP log record as text.
    fn body(log: &ScopedLog) -> String {
        match log.record.body.clone().and_then(|b| b.value) {
            Some(any_value::Value::StringValue(text)) => text,
            other => panic!("a string body, not {other:?}"),
        }
    }

    #[test]
    fn every_kind_and_outcome_has_its_cloudflare_name() {
        for (name, kind, text) in [
            ("http.request", InvocationKind::Request, "request"),
            ("job", InvocationKind::Job, "job"),
            ("event.deliver", InvocationKind::Event, "event"),
            ("service.pass", InvocationKind::Scheduled, "scheduled"),
            ("scheduler.scan", InvocationKind::Scheduled, "scheduled"),
            ("plugin.call", InvocationKind::PluginCall, "plugin_call"),
        ] {
            assert_eq!(InvocationKind::of_span(name), Some(kind));
            assert_eq!(kind.as_str(), text);
        }
        assert_eq!(Outcome::Ok.as_str(), "ok");
        assert_eq!(Outcome::Exception.as_str(), "exception");
        assert_eq!(Outcome::Canceled.as_str(), "canceled");
        assert_eq!(Outcome::ExceededDeadline.as_str(), "exceededDeadline");
    }

    #[test]
    fn a_recorded_outcome_wins_over_the_status() {
        for (recorded, outcome) in [
            ("cancelled", Outcome::Canceled),
            ("canceled", Outcome::Canceled),
            ("timed_out", Outcome::ExceededDeadline),
            ("deadline_exceeded", Outcome::ExceededDeadline),
            ("exceededDeadline", Outcome::ExceededDeadline),
            ("failed", Outcome::Exception),
            ("error", Outcome::Exception),
            ("succeeded", Outcome::Ok),
            ("done", Outcome::Ok),
            ("ok", Outcome::Ok),
        ] {
            let mut span = finished("job", vec![OtelKeyValue::new("outcome", recorded)]);
            span.status = Status::error("ignored");
            assert_eq!(Outcome::of_span(&span), outcome, "{recorded}");
        }
        let mut unknown = finished("job", vec![OtelKeyValue::new("outcome", "odd")]);
        assert_eq!(Outcome::of_span(&unknown), Outcome::Ok);
        unknown.status = Status::error("boom");
        assert_eq!(Outcome::of_span(&unknown), Outcome::Exception);
        let served = finished("http.request", vec![OtelKeyValue::new("status", "502")]);
        assert_eq!(status_code(&served), Some(502));
        assert_eq!(Outcome::of_span(&served), Outcome::Exception);
        let fine = finished("http.request", vec![OtelKeyValue::new("status", 200_i64)]);
        assert_eq!(Outcome::of_span(&fine), Outcome::Ok);
    }

    #[test]
    fn every_level_has_a_severity() {
        assert_eq!(severity(Level::TRACE), SeverityNumber::Trace);
        assert_eq!(severity(Level::DEBUG), SeverityNumber::Debug);
        assert_eq!(severity(Level::INFO), SeverityNumber::Info);
        assert_eq!(severity(Level::WARN), SeverityNumber::Warn);
        assert_eq!(severity(Level::ERROR), SeverityNumber::Error);
    }

    #[test]
    fn times_before_the_epoch_are_zero() {
        assert_eq!(nanos(UNIX_EPOCH - Duration::from_secs(1)), 0);
        // Windows keeps `SystemTime` in 100 ns ticks, so a whole microsecond.
        assert_eq!(nanos(UNIX_EPOCH + Duration::from_micros(9)), 9_000);
    }

    #[test]
    fn the_reports_level_hides_paths_in_span_attributes_and_events() {
        let mut data = finished(
            "job",
            vec![
                OtelKeyValue::new("path", "/home/patron/books/Dune.m4b"),
                OtelKeyValue::new("count", 3_i64),
            ],
        );
        data.events.events.push(Event::new(
            "copied",
            data.start_time,
            vec![OtelKeyValue::new("title", "Dune")],
            0,
        ));
        let kept = span(data.clone(), Redaction::Secrets);
        let kept = serde_json::to_string(&kept).unwrap();
        assert!(kept.contains("/home/patron/books/Dune.m4b"), "{kept}");
        assert!(kept.contains("Dune"), "{kept}");
        let hidden = span(data, Redaction::Reports);
        assert_eq!(hidden.attributes.len(), 2);
        let hidden = serde_json::to_string(&hidden).unwrap();
        assert!(!hidden.contains("/home/patron"), "{hidden}");
        assert!(!hidden.contains("\"Dune\""), "{hidden}");
    }

    #[test]
    fn other_spans_have_no_invocation_log() {
        assert!(invocation_log(&finished("db.batch", vec![]), Redaction::Secrets).is_none());
    }

    #[test]
    fn a_request_log_names_its_route_status_and_plugin() {
        let data = finished(
            "http.request",
            vec![
                OtelKeyValue::new("method", "GET"),
                OtelKeyValue::new("route", "/api/works/{id}"),
                OtelKeyValue::new("status", 200_i64),
                OtelKeyValue::new("plugin", "libro"),
            ],
        );
        let log = invocation_log(&data, Redaction::Secrets).unwrap();
        assert_eq!(log.scope, INVOCATION_SCOPE);
        assert_eq!(body(&log), "GET /api/works/{id}");
        assert_eq!(log.record.event_name, "invocation");
        assert_eq!(log.record.severity_number, SeverityNumber::Info as i32);
        assert_eq!(log.record.trace_id, vec![7; 16]);
        assert_eq!(log.record.span_id, vec![8; 8]);
        assert_eq!(
            log_attribute(&log, "status"),
            Some(any_value::Value::IntValue(200))
        );
        assert_eq!(
            log_attribute(&log, PLUGIN_ATTRIBUTE),
            Some(any_value::Value::StringValue("libro".into()))
        );
        assert_eq!(
            log_attribute(&log, "kind"),
            Some(any_value::Value::StringValue("request".into()))
        );
        match log_attribute(&log, "duration_ms") {
            Some(any_value::Value::DoubleValue(ms)) => assert!((ms - 250.0).abs() < 1.0),
            other => panic!("a duration, not {other:?}"),
        }
    }

    #[test]
    fn each_kind_of_work_names_itself_in_the_body() {
        let cases = [
            (
                finished("job", vec![OtelKeyValue::new("job_kind", "library.scan")]),
                "job library.scan",
            ),
            (
                finished("event.deliver", vec![OtelKeyValue::new("event_id", "e-1")]),
                "e-1",
            ),
            (
                finished(
                    "event.deliver",
                    vec![OtelKeyValue::new("event_type", "book.added")],
                ),
                "book.added",
            ),
            (
                finished(
                    "service.pass",
                    vec![OtelKeyValue::new("service", "discover")],
                ),
                "discover",
            ),
            (finished("scheduler.scan", vec![]), "scheduler.scan"),
            (
                finished(
                    "plugin.call",
                    vec![OtelKeyValue::new("method", "storefront")],
                ),
                "plugin.call storefront",
            ),
            (finished("http.request", vec![]), "? ?"),
        ];
        for (data, expected) in cases {
            let log = invocation_log(&data, Redaction::Secrets).unwrap();
            assert!(
                body(&log).contains(expected),
                "{} vs {expected}",
                body(&log)
            );
            assert_eq!(log_attribute(&log, "status"), None);
        }
    }

    #[test]
    fn a_failed_unit_of_work_logs_a_warning() {
        let mut data = finished("job", vec![]);
        data.status = Status::error("boom");
        let log = invocation_log(&data, Redaction::Reports).unwrap();
        assert_eq!(log.record.severity_number, SeverityNumber::Warn as i32);
        assert_eq!(
            log_attribute(&log, "outcome"),
            Some(any_value::Value::StringValue("exception".into()))
        );
    }
}
