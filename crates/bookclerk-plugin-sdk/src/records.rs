//! Helpers for observability destinations that take logs in the `records`
//! encoding (`[observability] encoding = "records"`) and speak a protocol
//! other than OTLP: Loki's push API, Splunk's HTTP Event Collector, syslog
//! (RFC 5424) and GELF.
//!
//! A `records` batch body is one JSON document: a `resource` object of the
//! host's resource attributes and a `records` array, each record mirroring
//! the OTLP log data model with plain JSON values. [`parse_records`] reads
//! it; the format helpers turn it into each protocol's shape. They are pure
//! and match the TypeScript (`@bookclerk/plugin-sdk/records`) and Python
//! (`bookclerk_plugin_sdk.workerd`) helpers, which the shared fixture
//! `records-formats.json` checks.

use std::collections::{BTreeMap, HashSet};
use std::fmt;

use bookclerk_plugin_abi::MAX_OBSERVABILITY_BATCH_BYTES;
use chrono::DateTime;
use serde::de::{Deserializer, MapAccess, Visitor};
use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{json, Map, Number, Value};

/// Default [`SyslogOptions::max_bytes`], what RFC 5425 receivers should take.
pub const SYSLOG_DEFAULT_MAX_BYTES: usize = 8192;

/// Smallest [`SyslogOptions::max_bytes`]: room for the header.
pub const SYSLOG_MIN_MAX_BYTES: usize = 480;

/// Default SD-ID (32473 is the private enterprise number for documentation).
pub const SYSLOG_DEFAULT_SD_ID: &str = "bookclerk@32473";

/// Largest integer a JSON number carries exactly in every SDK (2^53 - 1).
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// Why a records body or a format option was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RecordsError {
    /// The body is not a records document.
    #[error("records: {0}")]
    Body(String),
    /// A format option is out of range.
    #[error("syslog: {0}")]
    Option(String),
}

/// Attributes in the order the document lists them; a repeated key keeps
/// its last value at its first place, as JSON parsers in the other SDKs do.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Attributes(pub Vec<(String, Value)>);

impl Attributes {
    /// The value of `key`, when present.
    ///
    /// # Arguments
    ///
    /// * `key` - The attribute name.
    ///
    /// # Returns
    ///
    /// The value, or `None` when the attributes do not carry `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value)
    }

    /// The text of `key` when it is set and not empty.
    fn text(&self, key: &str) -> Option<String> {
        self.get(key).and_then(value_text).filter(|t| !t.is_empty())
    }
}

impl<'de> Deserialize<'de> for Attributes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        /// Reads a JSON object into an ordered list.
        struct Ordered;
        impl<'de> Visitor<'de> for Ordered {
            type Value = Attributes;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Attributes, A::Error> {
                let mut out: Vec<(String, Value)> = Vec::new();
                let mut seen = HashSet::new();
                while let Some((key, value)) = map.next_entry::<String, Value>()? {
                    if seen.insert(key.clone()) {
                        out.push((key, value));
                    } else if let Some(slot) = out.iter_mut().find(|(name, _)| *name == key) {
                        slot.1 = value;
                    }
                }
                Ok(Attributes(out))
            }
        }
        deserializer.deserialize_map(Ordered)
    }
}

/// One log record of a `records` batch.
#[derive(Debug, Clone, PartialEq)]
pub struct LogRecordEntry {
    /// When the event happened, in nanoseconds since the Unix epoch.
    pub time_unix_nano: u64,
    /// When the host saw it, in nanoseconds since the Unix epoch.
    pub observed_time_unix_nano: u64,
    /// OTel severity number: 1-4 TRACE, 5-8 DEBUG, 9-12 INFO, 13-16 WARN,
    /// 17-20 ERROR, 21-24 FATAL; 0 unset.
    pub severity_number: i64,
    /// Severity as the source spelled it (`INFO`); may be empty.
    pub severity_text: String,
    /// The message: usually a string.
    pub body: Value,
    /// The record's attributes.
    pub attributes: Attributes,
    /// Trace id as lower-case hex, when the record has one.
    pub trace_id: Option<String>,
    /// Span id as lower-case hex, when the record has one.
    pub span_id: Option<String>,
    /// Instrumentation scope (the source's module).
    pub scope: String,
    /// The event the record names, when it names one.
    pub event_name: Option<String>,
}

/// A parsed `records` batch body.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RecordsDocument {
    /// The host's resource attributes (`service.name`, ...).
    pub resource: Attributes,
    /// The batch's records, in order.
    pub records: Vec<LogRecordEntry>,
}

/// The wire shape of the document, its parts unread.
#[derive(Deserialize)]
struct RawDocument<'a> {
    /// An object.
    #[serde(borrow)]
    resource: Option<&'a RawValue>,
    /// An array of records.
    #[serde(borrow)]
    records: Option<&'a RawValue>,
}

/// Parses a `records` batch body.
///
/// # Arguments
///
/// * `body` - The batch's `body`, at most `MAX_OBSERVABILITY_BATCH_BYTES`.
///
/// # Returns
///
/// The document.
///
/// # Errors
///
/// [`RecordsError::Body`] when the body is larger than a batch may be or is
/// not a records document.
pub fn parse_records(body: &[u8]) -> Result<RecordsDocument, RecordsError> {
    let bad = |what: &str| RecordsError::Body(what.to_string());
    let cap = usize::try_from(MAX_OBSERVABILITY_BATCH_BYTES).unwrap_or(usize::MAX);
    if body.len() > cap {
        return Err(bad("the body is larger than a batch may be"));
    }
    let text = String::from_utf8_lossy(body);
    let top: Value = serde_json::from_str(&text).map_err(|_| bad("the body is not JSON"))?;
    if !top.is_object() {
        return Err(bad("the body is not an object"));
    }
    let raw: RawDocument<'_> =
        serde_json::from_str(&text).map_err(|_| bad("the body is not an object"))?;
    let resource = raw
        .resource
        .and_then(|value| serde_json::from_str::<Attributes>(value.get()).ok())
        .ok_or_else(|| bad("`resource` is not an object"))?;
    let items = raw
        .records
        .and_then(|value| serde_json::from_str::<Vec<&RawValue>>(value.get()).ok())
        .ok_or_else(|| bad("`records` is not an array"))?;
    let records = items
        .into_iter()
        .enumerate()
        .map(|(index, item)| parse_record(item, index))
        .collect::<Result<_, _>>()?;
    Ok(RecordsDocument { resource, records })
}

/// Checks and converts one record.
///
/// # Arguments
///
/// * `value` - The record's JSON.
/// * `index` - Its place in the batch, for the error.
///
/// # Errors
///
/// [`RecordsError::Body`] naming the first bad field.
fn parse_record(value: &RawValue, index: usize) -> Result<LogRecordEntry, RecordsError> {
    let bad = |field: &str| RecordsError::Body(format!("record {index} has a bad `{field}`"));
    if !value.get().trim_start().starts_with('{') {
        return Err(bad("record"));
    }
    // Fields unread (a JSON `null` stays a value), so attributes keep their
    // order and a present `null` differs from an absent field.
    let fields: BTreeMap<String, &RawValue> =
        serde_json::from_str(value.get()).map_err(|_| bad("record"))?;
    let field = |name: &str| fields.get(name).copied();
    let read = |value: Option<&RawValue>| -> Option<Value> {
        value.and_then(|v| serde_json::from_str(v.get()).ok())
    };
    let time = |value: Option<&RawValue>, field: &str| match read(value) {
        Some(Value::String(text))
            if (1..=20).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit()) =>
        {
            text.parse::<u64>().map_err(|_| bad(field))
        }
        _ => Err(bad(field)),
    };
    let time_unix_nano = time(field("timeUnixNano"), "timeUnixNano")?;
    let observed_time_unix_nano = time(field("observedTimeUnixNano"), "observedTimeUnixNano")?;
    let severity_number = read(field("severityNumber"))
        .as_ref()
        .and_then(integral)
        .ok_or_else(|| bad("severityNumber"))?;
    let Some(Value::String(severity_text)) = read(field("severityText")) else {
        return Err(bad("severityText"));
    };
    let attributes = field("attributes")
        .and_then(|v| serde_json::from_str::<Attributes>(v.get()).ok())
        .ok_or_else(|| bad("attributes"))?;
    let Some(Value::String(scope)) = read(field("scope")) else {
        return Err(bad("scope"));
    };
    let optional = |value: Option<&RawValue>, field: &str| match value {
        None => Ok(None),
        Some(_) => match read(value) {
            Some(Value::String(text)) => Ok(Some(text)),
            _ => Err(bad(field)),
        },
    };
    Ok(LogRecordEntry {
        time_unix_nano,
        observed_time_unix_nano,
        severity_number,
        severity_text,
        body: read(field("body")).ok_or_else(|| bad("body"))?,
        attributes,
        trace_id: optional(field("traceId"), "traceId")?,
        span_id: optional(field("spanId"), "spanId")?,
        scope,
        event_name: optional(field("eventName"), "eventName")?,
    })
}

/// A JSON number that holds a whole value, as an `i64`.
fn integral(value: &Value) -> Option<i64> {
    let Value::Number(number) = value else {
        return None;
    };
    if let Some(n) = number.as_i64() {
        return Some(n);
    }
    let float = number.as_f64()?;
    // Whole floats such as `13.0` count, as JavaScript and Python read them.
    #[allow(clippy::cast_possible_truncation)] // checked whole and in range
    (float.fract() == 0.0 && float.abs() <= MAX_SAFE_INTEGER).then_some(float as i64)
}

/// A value as text.
///
/// # Arguments
///
/// * `value` - A plain JSON value.
///
/// # Returns
///
/// A string as it is, `true`/`false`, a number in its shortest form, arrays
/// and objects as compact JSON, or `None` for `null`.
#[must_use]
pub fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Number(number) => Some(number_text(number)),
        Value::Array(_) | Value::Object(_) => Some(value.to_string()),
    }
}

/// A number as JavaScript's `String` writes it, for the common cases.
fn number_text(number: &Number) -> String {
    if number.is_i64() || number.is_u64() {
        return number.to_string();
    }
    match number.as_f64() {
        Some(float) if float.fract() == 0.0 && float.abs() < 1e21 => format!("{float:.0}"),
        Some(float) => float.to_string(),
        None => number.to_string(),
    }
}

/// The text of a record's body; an absent body is empty.
#[must_use]
pub fn body_text(record: &LogRecordEntry) -> String {
    value_text(&record.body).unwrap_or_default()
}

/// The syslog severity (RFC 5424, 0 emergency to 7 debug) of an OTel
/// severity number: 7 for TRACE and DEBUG, 6 for INFO or unset, 4 for
/// WARN, 3 for ERROR, 2 for FATAL.
#[must_use]
pub fn syslog_severity(severity_number: i64) -> u8 {
    match severity_number {
        21.. => 2,
        17..=20 => 3,
        13..=16 => 4,
        1..=8 => 7,
        _ => 6,
    }
}

/// The lower-case level name of a record: its severity text, else the
/// name of its severity number's range (`trace` to `fatal`, `unknown`).
#[must_use]
pub fn level_name(record: &LogRecordEntry) -> String {
    if !record.severity_text.is_empty() {
        return record.severity_text.to_lowercase();
    }
    match record.severity_number {
        21.. => "fatal",
        17..=20 => "error",
        13..=16 => "warn",
        9..=12 => "info",
        5..=8 => "debug",
        1..=4 => "trace",
        _ => "unknown",
    }
    .to_string()
}

/// A record's time in nanoseconds: its own, else when the host saw it.
#[must_use]
pub fn record_time(record: &LogRecordEntry) -> u64 {
    if record.time_unix_nano == 0 {
        record.observed_time_unix_nano
    } else {
        record.time_unix_nano
    }
}

/// Seconds since the Unix epoch with millisecond precision, as Splunk HEC
/// and GELF take a timestamp.
#[must_use]
pub fn epoch_seconds(nanos: u64) -> f64 {
    // Milliseconds since the epoch stay below 2^53 until the year 287396.
    #[allow(clippy::cast_precision_loss)]
    let millis = (nanos / 1_000_000) as f64;
    millis / 1000.0
}

/// A seconds value as a JSON number.
fn seconds_value(nanos: u64) -> Value {
    Number::from_f64(epoch_seconds(nanos)).map_or(Value::Null, Value::Number)
}

/// A name made safe for a Loki label or structured metadata key: every
/// character outside `[A-Za-z0-9_]` becomes `_`, and a leading digit gets
/// a `_` before it; `_` for an empty name.
#[must_use]
pub fn loki_label_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

/// Options for [`loki_push`].
#[derive(Debug, Clone)]
pub struct LokiOptions {
    /// Attribute names to send as stream labels besides `service_name` and
    /// `level`, looked up on the record then the resource. Keep them few.
    pub labels: Vec<String>,
    /// Whether to send the other attributes, the ids and the scope as
    /// structured metadata (Loki 3 and later).
    pub structured_metadata: bool,
}

impl Default for LokiOptions {
    fn default() -> Self {
        Self {
            labels: Vec::new(),
            structured_metadata: true,
        }
    }
}

/// Turns a records document into a Loki push request (JSON).
///
/// Each record becomes one line (its body text) in the stream of its
/// labels: `service_name` from the resource, `level` and any of
/// `options.labels` the record or resource carries. Other attributes,
/// `trace_id`, `span_id` and `scope_name` go into structured metadata.
///
/// # Returns
///
/// `{"streams": [...]}`, streams in order of their first record.
#[must_use]
pub fn loki_push(doc: &RecordsDocument, options: &LokiOptions) -> Value {
    let service = doc.resource.text("service.name");
    let mut order: Vec<BTreeMap<String, String>> = Vec::new();
    let mut streams: Vec<Vec<Value>> = Vec::new();
    for record in &doc.records {
        let mut labels = BTreeMap::new();
        if let Some(service) = &service {
            labels.insert("service_name".to_string(), service.clone());
        }
        labels.insert("level".to_string(), level_name(record));
        let mut promoted = HashSet::new();
        for name in &options.labels {
            let value = record
                .attributes
                .get(name)
                .filter(|v| !v.is_null())
                .or_else(|| doc.resource.get(name));
            let Some(text) = value.and_then(value_text).filter(|t| !t.is_empty()) else {
                continue;
            };
            labels.insert(loki_label_name(name), text);
            promoted.insert(name.as_str());
        }
        let slot = match order.iter().position(|known| *known == labels) {
            Some(slot) => slot,
            None => {
                order.push(labels);
                streams.push(Vec::new());
                order.len() - 1
            }
        };
        let time = record_time(record).to_string();
        let line = body_text(record);
        let entry = if options.structured_metadata {
            let mut metadata = Map::new();
            for (name, value) in &record.attributes.0 {
                if promoted.contains(name.as_str()) {
                    continue;
                }
                if let Some(text) = value_text(value) {
                    metadata.insert(loki_label_name(name), Value::String(text));
                }
            }
            if let Some(id) = &record.trace_id {
                metadata.insert("trace_id".into(), Value::String(id.clone()));
            }
            if let Some(id) = &record.span_id {
                metadata.insert("span_id".into(), Value::String(id.clone()));
            }
            metadata.insert("scope_name".into(), Value::String(record.scope.clone()));
            json!([time, line, metadata])
        } else {
            json!([time, line])
        };
        if let Some(values) = streams.get_mut(slot) {
            values.push(entry);
        }
    }
    let streams: Vec<Value> = order
        .into_iter()
        .zip(streams)
        .map(|(labels, values)| json!({ "stream": labels, "values": values }))
        .collect();
    json!({ "streams": streams })
}

/// Options for [`hec_events`].
#[derive(Debug, Clone, Default)]
pub struct HecOptions {
    /// The index; the token's default when `None`.
    pub index: Option<String>,
    /// `host`; default the resource's `host.name`, else
    /// `service.instance.id`.
    pub host: Option<String>,
    /// `source`; default the resource's `service.name`.
    pub source: Option<String>,
    /// `sourcetype`; default `bookclerk:log`.
    pub sourcetype: Option<String>,
}

/// Turns a records document into Splunk HEC events, one per record.
///
/// `fields` carries `severity` (the level name), `trace_id`, `span_id`,
/// `scope` and every attribute that is not `null`, each as text. Join them
/// with [`hec_body`].
#[must_use]
pub fn hec_events(doc: &RecordsDocument, options: &HecOptions) -> Vec<Value> {
    let host = options.host.clone().or_else(|| {
        doc.resource
            .text("host.name")
            .or_else(|| doc.resource.text("service.instance.id"))
    });
    let source = options
        .source
        .clone()
        .or_else(|| doc.resource.text("service.name"));
    let sourcetype = options
        .sourcetype
        .clone()
        .unwrap_or_else(|| "bookclerk:log".to_string());
    doc.records
        .iter()
        .map(|record| {
            let mut fields = Map::new();
            for (name, value) in &record.attributes.0 {
                if let Some(text) = value_text(value) {
                    fields.insert(name.clone(), Value::String(text));
                }
            }
            fields.insert("severity".into(), Value::String(level_name(record)));
            if let Some(id) = &record.trace_id {
                fields.insert("trace_id".into(), Value::String(id.clone()));
            }
            if let Some(id) = &record.span_id {
                fields.insert("span_id".into(), Value::String(id.clone()));
            }
            fields.insert("scope".into(), Value::String(record.scope.clone()));
            let mut event = Map::new();
            event.insert("time".into(), seconds_value(record_time(record)));
            event.insert("sourcetype".into(), Value::String(sourcetype.clone()));
            event.insert("event".into(), Value::String(body_text(record)));
            event.insert("fields".into(), Value::Object(fields));
            if let Some(host) = &host {
                event.insert("host".into(), Value::String(host.clone()));
            }
            if let Some(source) = &source {
                event.insert("source".into(), Value::String(source.clone()));
            }
            if let Some(index) = &options.index {
                event.insert("index".into(), Value::String(index.clone()));
            }
            Value::Object(event)
        })
        .collect()
}

/// Joins HEC events into one request body, one JSON object per line.
#[must_use]
pub fn hec_body(events: &[Value]) -> String {
    events
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Options for [`syslog_line`].
#[derive(Debug, Clone)]
pub struct SyslogOptions {
    /// Facility, 0 to 23 (1, user-level, by default).
    pub facility: u8,
    /// HOSTNAME; default the resource's `host.name`, else
    /// `service.instance.id`.
    pub hostname: Option<String>,
    /// APP-NAME; default the resource's `service.name`.
    pub app_name: Option<String>,
    /// MSGID; default `-`.
    pub msgid: Option<String>,
    /// SD-ID of the structured data element.
    pub structured_data_id: String,
    /// Whether MSG starts with a byte order mark, marking it UTF-8.
    pub bom: bool,
    /// Longest message in bytes, at least [`SYSLOG_MIN_MAX_BYTES`].
    pub max_bytes: usize,
}

impl Default for SyslogOptions {
    fn default() -> Self {
        Self {
            facility: 1,
            hostname: None,
            app_name: None,
            msgid: None,
            structured_data_id: SYSLOG_DEFAULT_SD_ID.to_string(),
            bom: false,
            max_bytes: SYSLOG_DEFAULT_MAX_BYTES,
        }
    }
}

/// Text cut to printable US-ASCII (33-126) and `max` characters, or `-`.
fn header_field(text: Option<&str>, max: usize) -> String {
    let kept: String = text
        .unwrap_or_default()
        .chars()
        .filter(|c| ('\x21'..='\x7e').contains(c))
        .take(max)
        .collect();
    if kept.is_empty() {
        "-".to_string()
    } else {
        kept
    }
}

/// An SD-NAME: printable US-ASCII except `=`, space, `]` and `"`, at most
/// 32 characters; others become `_`; `_` for an empty name.
#[must_use]
pub fn syslog_sd_name(name: &str) -> String {
    let out: String = name
        .chars()
        .map(|c| {
            if ('\x21'..='\x7e').contains(&c) && !matches!(c, '=' | ']' | '"') {
                c
            } else {
                '_'
            }
        })
        .take(32)
        .collect();
    if out.is_empty() {
        "_".to_string()
    } else {
        out
    }
}

/// Escapes a PARAM-VALUE: `"`, `\` and `]` get a backslash.
fn sd_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        if matches!(c, '"' | '\\' | ']') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// An RFC 3339 UTC time with microseconds, as RFC 5424 takes it
/// (`YYYY-MM-DDTHH:MM:SS.ffffffZ`).
#[must_use]
pub fn syslog_timestamp(nanos: u64) -> String {
    let seconds = i64::try_from(nanos / 1_000_000_000).unwrap_or(i64::MAX);
    let micros = (nanos / 1000) % 1_000_000;
    let stamp = DateTime::from_timestamp(seconds, 0).map_or_else(
        || "1970-01-01T00:00:00".to_string(),
        |time| time.format("%Y-%m-%dT%H:%M:%S").to_string(),
    );
    format!("{stamp}.{micros:06}Z")
}

/// Cuts `text` to at most `max` UTF-8 bytes on a character boundary.
fn cut_utf8(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text.get(..end).unwrap_or_default()
}

/// Formats one record as an RFC 5424 syslog message.
///
/// `<PRI>1 TIMESTAMP HOSTNAME APP-NAME - MSGID [SD] MSG`: one structured
/// data element with `trace_id`, `span_id`, `scope` and each attribute
/// (names made safe by [`syslog_sd_name`]); MSG the body text. A message
/// longer than `max_bytes` loses the end of MSG, then the structured data
/// if the header leaves no room for it. Frame it with [`syslog_frame`].
///
/// # Errors
///
/// [`RecordsError::Option`] when `facility` is above 23 or `max_bytes` is
/// below [`SYSLOG_MIN_MAX_BYTES`].
pub fn syslog_line(
    record: &LogRecordEntry,
    resource: &Attributes,
    options: &SyslogOptions,
) -> Result<String, RecordsError> {
    if options.facility > 23 {
        return Err(RecordsError::Option("facility must be 0 to 23".into()));
    }
    if options.max_bytes < SYSLOG_MIN_MAX_BYTES {
        return Err(RecordsError::Option(format!(
            "maxBytes must be at least {SYSLOG_MIN_MAX_BYTES}"
        )));
    }
    let pri = u32::from(options.facility) * 8 + u32::from(syslog_severity(record.severity_number));
    let time = record_time(record);
    let hostname = options.hostname.clone().or_else(|| {
        resource
            .text("host.name")
            .or_else(|| resource.text("service.instance.id"))
    });
    let app_name = options
        .app_name
        .clone()
        .or_else(|| resource.text("service.name"));
    let stamp = if time == 0 {
        "-".to_string()
    } else {
        syslog_timestamp(time)
    };
    let header = format!(
        "<{pri}>1 {stamp} {} {} - {}",
        header_field(hostname.as_deref(), 255),
        header_field(app_name.as_deref(), 48),
        header_field(options.msgid.as_deref(), 32),
    );
    let mut params = Vec::new();
    if let Some(id) = &record.trace_id {
        params.push(format!("trace_id=\"{}\"", sd_value(id)));
    }
    if let Some(id) = &record.span_id {
        params.push(format!("span_id=\"{}\"", sd_value(id)));
    }
    params.push(format!("scope=\"{}\"", sd_value(&record.scope)));
    for (name, value) in &record.attributes.0 {
        if let Some(text) = value_text(value) {
            params.push(format!("{}=\"{}\"", syslog_sd_name(name), sd_value(&text)));
        }
    }
    let mut sd = format!(
        "[{} {}]",
        syslog_sd_name(&options.structured_data_id),
        params.join(" ")
    );
    if header.len() + sd.len() + 2 > options.max_bytes {
        sd = "-".to_string();
    }
    let head = format!("{header} {sd} ");
    let message = format!(
        "{}{}",
        if options.bom { "\u{feff}" } else { "" },
        body_text(record)
    );
    let room = options.max_bytes.saturating_sub(head.len());
    Ok(format!("{head}{}", cut_utf8(&message, room)))
}

/// Frames a syslog message for a stream (RFC 6587 octet counting, as RFC
/// 5425 requires over TLS): its length in bytes, a space, the message.
#[must_use]
pub fn syslog_frame(line: &str) -> Vec<u8> {
    let mut out = format!("{} ", line.len()).into_bytes();
    out.extend_from_slice(line.as_bytes());
    out
}

/// Options for [`gelf_message`].
#[derive(Debug, Clone, Default)]
pub struct GelfOptions {
    /// `host`; default the resource's `host.name`, then
    /// `service.instance.id`, `service.name`, then `bookclerk`.
    pub host: Option<String>,
}

/// A GELF additional field name for an attribute, with its leading `_`:
/// characters outside `[A-Za-z0-9_.-]` become `_`; `id` (GELF reserves
/// `_id`) becomes `id_`.
#[must_use]
pub fn gelf_field_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out == "id" {
        out.push('_');
    }
    format!("_{out}")
}

/// Formats one record as a GELF 1.1 message.
///
/// Additional fields: `_trace_id`, `_span_id`, `_scope`, `_severity` (the
/// level name) and each attribute, numbers as numbers and anything else as
/// text ([`gelf_field_name`] names them).
#[must_use]
pub fn gelf_message(
    record: &LogRecordEntry,
    resource: &Attributes,
    options: &GelfOptions,
) -> Value {
    let body = body_text(record);
    let line = body.split('\n').next().unwrap_or_default();
    let first = line.strip_suffix('\r').unwrap_or(line);
    let host = options
        .host
        .clone()
        .or_else(|| resource.text("host.name"))
        .or_else(|| resource.text("service.instance.id"))
        .or_else(|| resource.text("service.name"))
        .unwrap_or_else(|| "bookclerk".to_string());
    let mut message = Map::new();
    message.insert("version".into(), Value::String("1.1".into()));
    message.insert("host".into(), Value::String(host));
    message.insert(
        "short_message".into(),
        Value::String(if first.is_empty() { "-" } else { first }.to_string()),
    );
    message.insert("timestamp".into(), seconds_value(record_time(record)));
    message.insert(
        "level".into(),
        Value::from(syslog_severity(record.severity_number)),
    );
    if body.contains('\n') {
        message.insert("full_message".into(), Value::String(body.clone()));
    }
    for (name, value) in &record.attributes.0 {
        let field = match value {
            Value::Null => continue,
            Value::Number(_) => value.clone(),
            _ => Value::String(value_text(value).unwrap_or_default()),
        };
        message.insert(gelf_field_name(name), field);
    }
    message.insert("_severity".into(), Value::String(level_name(record)));
    if let Some(id) = &record.trace_id {
        message.insert("_trace_id".into(), Value::String(id.clone()));
    }
    if let Some(id) = &record.span_id {
        message.insert("_span_id".into(), Value::String(id.clone()));
    }
    message.insert("_scope".into(), Value::String(record.scope.clone()));
    Value::Object(message)
}

#[cfg(test)]
#[allow(clippy::missing_panics_doc)]
#[path = "records_tests.rs"]
mod tests;
