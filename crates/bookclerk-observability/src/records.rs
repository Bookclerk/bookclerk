//! The records encoding: logs as plain JSON records for destinations that
//! speak another protocol than OTLP (Loki, Splunk HEC, syslog, GELF).
//!
//! A body is one JSON document:
//!
//! ```json
//! {
//!   "resource": { "service.name": "bookclerkd", "service.version": "1.2.3" },
//!   "records": [
//!     {
//!       "timeUnixNano": "1700000000000000000",
//!       "observedTimeUnixNano": "1700000000000000000",
//!       "severityNumber": 9,
//!       "severityText": "INFO",
//!       "body": "scan finished",
//!       "attributes": { "bookclerk.plugin": "audible" },
//!       "traceId": "0af7651916cd43dd8448eb211c80319c",
//!       "spanId": "b7ad6b7169203331",
//!       "scope": "bookclerk_library::scan"
//!     }
//!   ]
//! }
//! ```
//!
//! Each record mirrors the OTLP log data model. Times are decimal strings
//! (they pass 2^53); trace and span ids are lower-case hex and left out
//! when the record has none; attribute and body values are plain JSON
//! (strings, booleans, numbers, arrays and objects), an integer beyond
//! 2^53 or a non-finite double as a string and bytes as hex. A key
//! repeated in one attribute list keeps its last value. `eventName` is
//! present only when the record names an event.

use std::collections::{HashMap, HashSet};

use opentelemetry_proto::tonic::common::v1::{any_value, AnyValue, KeyValue};
use opentelemetry_proto::tonic::resource::v1::Resource;
use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};

use crate::record::ScopedLog;

/// Largest integer a JSON number carries exactly in every SDK (2^53 - 1).
const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

/// Encodes `logs` with `resource` as a records document.
///
/// # Errors
///
/// Returns an error when JSON serialization fails, which these types
/// never do in practice.
pub fn records_body(resource: &Resource, logs: &[ScopedLog]) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&Document {
        resource: Attributes(&resource.attributes),
        records: logs,
    })
    .map_err(|err| format!("records: {err}"))
}

/// Bytes `log` adds to a records document, comma included, for budgeting.
#[must_use]
pub fn record_size(log: &ScopedLog) -> usize {
    let mut counter = crate::encode::Counter::default();
    if serde_json::to_writer(&mut counter, &Entry(log)).is_err() {
        return usize::MAX;
    }
    counter.bytes().saturating_add(1)
}

/// The whole document.
struct Document<'a> {
    /// The resource's attributes, as one object.
    resource: Attributes<'a>,
    /// The records, in batch order.
    records: &'a [ScopedLog],
}

impl Serialize for Document<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(2))?;
        map.serialize_entry("resource", &self.resource)?;
        map.serialize_entry("records", &Records(self.records))?;
        map.end()
    }
}

/// The `records` array.
struct Records<'a>(&'a [ScopedLog]);

impl Serialize for Records<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for log in self.0 {
            seq.serialize_element(&Entry(log))?;
        }
        seq.end()
    }
}

/// One record.
struct Entry<'a>(&'a ScopedLog);

impl Serialize for Entry<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let record = &self.0.record;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("timeUnixNano", &record.time_unix_nano.to_string())?;
        map.serialize_entry(
            "observedTimeUnixNano",
            &record.observed_time_unix_nano.to_string(),
        )?;
        map.serialize_entry("severityNumber", &record.severity_number)?;
        map.serialize_entry("severityText", &record.severity_text)?;
        map.serialize_entry("body", &Value(record.body.as_ref()))?;
        map.serialize_entry("attributes", &Attributes(&record.attributes))?;
        if !record.trace_id.is_empty() {
            map.serialize_entry("traceId", &hex(&record.trace_id))?;
        }
        if !record.span_id.is_empty() {
            map.serialize_entry("spanId", &hex(&record.span_id))?;
        }
        map.serialize_entry("scope", &self.0.scope)?;
        if !record.event_name.is_empty() {
            map.serialize_entry("eventName", &record.event_name)?;
        }
        map.end()
    }
}

/// An attribute list as one JSON object; a repeated key keeps its last
/// value, at the place it first appeared.
struct Attributes<'a>(&'a [KeyValue]);

impl Serialize for Attributes<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut last: HashMap<&str, usize> = HashMap::with_capacity(self.0.len());
        for (index, kv) in self.0.iter().enumerate() {
            last.insert(kv.key.as_str(), index);
        }
        let mut seen: HashSet<&str> = HashSet::with_capacity(last.len());
        let mut map = serializer.serialize_map(Some(last.len()))?;
        for kv in self.0 {
            if !seen.insert(kv.key.as_str()) {
                continue;
            }
            let value = last
                .get(kv.key.as_str())
                .and_then(|index| self.0.get(*index))
                .and_then(|kv| kv.value.as_ref());
            map.serialize_entry(&kv.key, &Value(value))?;
        }
        map.end()
    }
}

/// One OTLP value as plain JSON.
struct Value<'a>(Option<&'a AnyValue>);

impl Serialize for Value<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Some(value) = self.0.and_then(|value| value.value.as_ref()) else {
            return serializer.serialize_none();
        };
        match value {
            any_value::Value::StringValue(text) => serializer.serialize_str(text),
            any_value::Value::BoolValue(flag) => serializer.serialize_bool(*flag),
            any_value::Value::IntValue(number) => {
                if (-MAX_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(number) {
                    serializer.serialize_i64(*number)
                } else {
                    serializer.serialize_str(&number.to_string())
                }
            }
            any_value::Value::DoubleValue(number) => {
                if number.is_finite() {
                    serializer.serialize_f64(*number)
                } else if number.is_nan() {
                    serializer.serialize_str("NaN")
                } else if *number > 0.0 {
                    serializer.serialize_str("Infinity")
                } else {
                    serializer.serialize_str("-Infinity")
                }
            }
            any_value::Value::BytesValue(bytes) => serializer.serialize_str(&hex(bytes)),
            any_value::Value::ArrayValue(array) => {
                let mut seq = serializer.serialize_seq(Some(array.values.len()))?;
                for item in &array.values {
                    seq.serialize_element(&Value(Some(item)))?;
                }
                seq.end()
            }
            any_value::Value::KvlistValue(list) => Attributes(&list.values).serialize(serializer),
            // A string-table reference only means something inside an OTLP
            // profiles request; logs never carry one.
            any_value::Value::StringValueStrindex(_) => serializer.serialize_none(),
        }
    }
}

/// Lower-case hex of `bytes`.
fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(char::from(DIGITS[usize::from(byte >> 4)]));
        out.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::encode::{resource, ResourceBase};
    use crate::record::{log_record, string_kv};
    use crate::settings::{DestinationOptions, Redaction};
    use bookclerk_config::telemetry_tap::TapLog;
    use opentelemetry_proto::tonic::common::v1::{ArrayValue, KeyValueList};

    /// One tapped log.
    fn log(message: &str, trace: bool) -> ScopedLog {
        log_record(
            &TapLog {
                time_unix_nano: 1_700_000_000_000_000_001,
                level: tracing::Level::WARN,
                target: "bookclerk_library::scan".into(),
                message: message.into(),
                fields: vec![("book".into(), "b-1".into())],
                trace_id: trace.then_some([0xab; 16]),
                span_id: trace.then_some([0xcd; 8]),
                plugin: Some("audible".into()),
            },
            Redaction::Secrets,
        )
    }

    /// A value holding `value`.
    fn any(value: any_value::Value) -> Option<AnyValue> {
        Some(AnyValue { value: Some(value) })
    }

    #[test]
    fn a_document_carries_the_resource_and_each_record() {
        let resource = resource(
            &ResourceBase {
                service_version: "1.2.3".into(),
                node_id: "node-1".into(),
                library_id: String::new(),
                host_name: None,
            },
            &DestinationOptions::default(),
        );
        let body = records_body(&resource, &[log("hello", true), log("again", false)]).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(value["resource"]["service.name"], "bookclerkd");
        assert_eq!(value["resource"]["service.instance.id"], "node-1");
        let first = &value["records"][0];
        assert_eq!(first["timeUnixNano"], "1700000000000000001");
        assert_eq!(first["observedTimeUnixNano"], "1700000000000000001");
        assert_eq!(first["severityNumber"], 13);
        assert_eq!(first["severityText"], "WARN");
        assert_eq!(first["body"], "hello");
        assert_eq!(first["attributes"]["book"], "b-1");
        assert_eq!(first["attributes"]["bookclerk.plugin"], "audible");
        assert_eq!(first["traceId"], "ab".repeat(16));
        assert_eq!(first["spanId"], "cd".repeat(8));
        assert_eq!(first["scope"], "bookclerk_library::scan");
        assert!(first.get("eventName").is_none());
        let second = &value["records"][1];
        assert!(second.get("traceId").is_none());
        assert!(second.get("spanId").is_none());
    }

    #[test]
    fn values_become_plain_json() {
        let mut log = log("x", false);
        log.record.event_name = "bookclerk.data_point".into();
        log.record.attributes = vec![
            string_kv("dup", "first"),
            KeyValue {
                key: "small".into(),
                value: any(any_value::Value::IntValue(42)),
                ..KeyValue::default()
            },
            KeyValue {
                key: "big".into(),
                value: any(any_value::Value::IntValue(i64::MAX)),
                ..KeyValue::default()
            },
            KeyValue {
                key: "nan".into(),
                value: any(any_value::Value::DoubleValue(f64::NAN)),
                ..KeyValue::default()
            },
            KeyValue {
                key: "inf".into(),
                value: any(any_value::Value::DoubleValue(f64::NEG_INFINITY)),
                ..KeyValue::default()
            },
            KeyValue {
                key: "half".into(),
                value: any(any_value::Value::DoubleValue(0.5)),
                ..KeyValue::default()
            },
            KeyValue {
                key: "flag".into(),
                value: any(any_value::Value::BoolValue(true)),
                ..KeyValue::default()
            },
            KeyValue {
                key: "bytes".into(),
                value: any(any_value::Value::BytesValue(vec![0, 255])),
                ..KeyValue::default()
            },
            KeyValue {
                key: "list".into(),
                value: any(any_value::Value::ArrayValue(ArrayValue {
                    values: vec![AnyValue {
                        value: Some(any_value::Value::StringValue("a".into())),
                    }],
                })),
                ..KeyValue::default()
            },
            KeyValue {
                key: "map".into(),
                value: any(any_value::Value::KvlistValue(KeyValueList {
                    values: vec![string_kv("k", "v")],
                })),
                ..KeyValue::default()
            },
            KeyValue {
                key: "none".into(),
                value: None,
                ..KeyValue::default()
            },
            string_kv("dup", "last"),
        ];
        let body = records_body(&Resource::default(), &[log]).unwrap();
        let text = std::str::from_utf8(&body).unwrap();
        // The repeated key appears once, at its first place.
        assert_eq!(text.matches("\"dup\"").count(), 1);
        let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let record = &value["records"][0];
        let attributes = &record["attributes"];
        assert_eq!(attributes["dup"], "last");
        assert_eq!(attributes["small"], 42);
        assert_eq!(attributes["big"], i64::MAX.to_string());
        assert_eq!(attributes["nan"], "NaN");
        assert_eq!(attributes["inf"], "-Infinity");
        assert_eq!(attributes["half"], 0.5);
        assert_eq!(attributes["flag"], true);
        assert_eq!(attributes["bytes"], "00ff");
        assert_eq!(attributes["list"], serde_json::json!(["a"]));
        assert_eq!(attributes["map"], serde_json::json!({"k": "v"}));
        assert!(attributes["none"].is_null());
        assert_eq!(record["eventName"], "bookclerk.data_point");
        assert_eq!(value["resource"], serde_json::json!({}));
    }

    #[test]
    fn record_sizes_bound_the_document() {
        let logs = vec![log("a", true), log("bb", false), log("ccc", true)];
        let budget: usize = logs.iter().map(record_size).sum();
        let body = records_body(&Resource::default(), &logs).unwrap();
        assert!(body.len() <= budget + 64, "{} > {budget}", body.len());
        assert!(body.len() + 64 >= budget);
    }
}
