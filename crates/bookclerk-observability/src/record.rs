//! OTLP records built from what the tap copies: log records from tracing
//! events, spans from the OpenTelemetry SDK, and invocation logs from the
//! spans that end a unit of work.

use std::borrow::Cow;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bookclerk_config::telemetry_tap::TapLog;
use opentelemetry::trace::Status;
use opentelemetry::Value;
use opentelemetry_proto::tonic::common::v1::{any_value, AnyValue, KeyValue};
use opentelemetry_proto::tonic::logs::v1::{LogRecord, SeverityNumber};
use opentelemetry_proto::tonic::trace::v1::Span;
use opentelemetry_sdk::trace::SpanData;
use tracing::Level;

use crate::settings::Redaction;

/// Attribute naming the plugin a record came from (the plugin key).
pub const PLUGIN_ATTRIBUTE: &str = "bookclerk.plugin";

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

/// What kind of unit of work an invocation is, as Cloudflare's invocation
/// logs and the built-in metrics name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InvocationKind {
    /// A web request (`http.request`).
    Request,
    /// A job run (`job`).
    Job,
    /// An event delivery (`event.deliver`).
    Event,
    /// A scheduled pass (`service.pass`, `scheduler.scan`).
    Scheduled,
    /// A host-to-plugin call (`plugin.call`).
    PluginCall,
}

impl InvocationKind {
    /// The kind of a span that ends a unit of work, by span name.
    #[must_use]
    pub fn of_span(name: &str) -> Option<Self> {
        match name {
            "http.request" => Some(Self::Request),
            "job" => Some(Self::Job),
            "event.deliver" => Some(Self::Event),
            "service.pass" | "scheduler.scan" => Some(Self::Scheduled),
            "plugin.call" => Some(Self::PluginCall),
            _ => None,
        }
    }

    /// The `kind` dimension and attribute value.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Job => "job",
            Self::Event => "event",
            Self::Scheduled => "scheduled",
            Self::PluginCall => "plugin_call",
        }
    }
}

/// How a unit of work ended, in Cloudflare's outcome names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Outcome {
    /// It finished.
    Ok,
    /// It failed.
    Exception,
    /// It was cancelled.
    Canceled,
    /// It ran past its deadline.
    ExceededDeadline,
}

impl Outcome {
    /// The `outcome` attribute value.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Exception => "exception",
            Self::Canceled => "canceled",
            Self::ExceededDeadline => "exceededDeadline",
        }
    }

    /// The outcome of a finished span: its `outcome` field when it recorded
    /// one, else its status (an error status is an exception, as is a web
    /// request answered with a 5xx).
    #[must_use]
    pub fn of_span(span: &SpanData) -> Self {
        if let Some(recorded) = attribute(span, "outcome") {
            match recorded.as_ref() {
                "canceled" | "cancelled" => return Self::Canceled,
                "exceededDeadline" | "deadline_exceeded" | "timed_out" => {
                    return Self::ExceededDeadline
                }
                "exception" | "error" | "failed" => return Self::Exception,
                "ok" | "succeeded" | "done" => return Self::Ok,
                _ => {}
            }
        }
        if matches!(span.status, Status::Error { .. }) {
            return Self::Exception;
        }
        if status_code(span).is_some_and(|code| code >= 500) {
            return Self::Exception;
        }
        Self::Ok
    }
}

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

/// A span's attribute as text, when it has one.
#[must_use]
pub fn attribute<'a>(span: &'a SpanData, key: &str) -> Option<Cow<'a, str>> {
    span.attributes
        .iter()
        .find(|kv| kv.key.as_str() == key)
        .map(|kv| kv.value.as_str())
}

/// The HTTP status a web request span recorded, if any.
#[must_use]
pub fn status_code(span: &SpanData) -> Option<u16> {
    let kv = span
        .attributes
        .iter()
        .find(|kv| kv.key.as_str() == "status")?;
    match &kv.value {
        Value::I64(code) => u16::try_from(*code).ok(),
        other => other.as_str().parse().ok(),
    }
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
fn redact(redaction: Redaction, key: &str, value: &str) -> String {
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
}
