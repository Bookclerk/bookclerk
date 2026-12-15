//! OTLP export requests and their encodings.
//!
//! The host encodes each batch once, in the encoding the destination
//! plugin declared: OTLP/HTTP JSON (the default, what Cloudflare's
//! destinations send) or binary protobuf, whose body is ready to POST to
//! an OTLP receiver's `/v1/logs`, `/v1/traces` or `/v1/metrics`; or, for
//! logs only, the records document of [`crate::records`].

use std::collections::BTreeMap;

use bookclerk_plugin_manifest::ObservabilityEncodingKind;
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use opentelemetry_proto::tonic::common::v1::{InstrumentationScope, KeyValue};
use opentelemetry_proto::tonic::logs::v1::{ResourceLogs, ScopeLogs};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};
use serde::Serialize;

use crate::record::{string_kv, ScopedLog, SPAN_SCOPE};
use crate::settings::DestinationOptions;

/// Default `service.name`.
pub const DEFAULT_SERVICE_NAME: &str = "bookclerkd";

/// What the host knows about itself, for OTel resource attributes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResourceBase {
    /// The build's version (`service.version`).
    pub service_version: String,
    /// This node's id (`service.instance.id`).
    pub node_id: String,
    /// The library's opaque id (`bookclerk.library.id`).
    pub library_id: String,
    /// This machine's host name, sent only when a destination asks.
    pub host_name: Option<String>,
}

/// The OTel resource one destination receives.
#[must_use]
pub fn resource(base: &ResourceBase, options: &DestinationOptions) -> Resource {
    let mut attributes = vec![
        string_kv(
            "service.name",
            options
                .service_name
                .as_deref()
                .unwrap_or(DEFAULT_SERVICE_NAME),
        ),
        string_kv("service.version", &base.service_version),
    ];
    if !base.node_id.is_empty() {
        attributes.push(string_kv("service.instance.id", &base.node_id));
    }
    if !base.library_id.is_empty() {
        attributes.push(string_kv("bookclerk.library.id", &base.library_id));
    }
    if let Some(environment) = &options.environment {
        attributes.push(string_kv("deployment.environment.name", environment));
    }
    if options.host_name {
        if let Some(host) = &base.host_name {
            attributes.push(string_kv("host.name", host));
        }
    }
    Resource {
        attributes,
        dropped_attributes_count: 0,
        entity_refs: Vec::new(),
    }
}

/// A logs export request: the records grouped by scope, in order of first
/// appearance within each scope.
#[must_use]
pub fn logs_request(resource: Resource, logs: Vec<ScopedLog>) -> ExportLogsServiceRequest {
    let mut scopes: BTreeMap<String, Vec<_>> = BTreeMap::new();
    for log in logs {
        scopes.entry(log.scope).or_default().push(log.record);
    }
    ExportLogsServiceRequest {
        resource_logs: vec![ResourceLogs {
            resource: Some(resource),
            scope_logs: scopes
                .into_iter()
                .map(|(name, log_records)| ScopeLogs {
                    scope: Some(scope(name)),
                    log_records,
                    schema_url: String::new(),
                })
                .collect(),
            schema_url: String::new(),
        }],
    }
}

/// A traces export request.
#[must_use]
pub fn traces_request(resource: Resource, spans: Vec<Span>) -> ExportTraceServiceRequest {
    ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            resource: Some(resource),
            scope_spans: vec![ScopeSpans {
                scope: Some(scope(SPAN_SCOPE.to_string())),
                spans,
                schema_url: String::new(),
            }],
            schema_url: String::new(),
        }],
    }
}

/// A metrics export request with `resource` in place of the SDK's.
#[must_use]
pub fn metrics_request(
    resource: Resource,
    mut request: ExportMetricsServiceRequest,
) -> ExportMetricsServiceRequest {
    for metrics in &mut request.resource_metrics {
        metrics.resource = Some(resource.clone());
    }
    request
}

/// An instrumentation scope named `name`.
fn scope(name: String) -> InstrumentationScope {
    InstrumentationScope {
        name,
        version: String::new(),
        attributes: Vec::<KeyValue>::new(),
        dropped_attributes_count: 0,
    }
}

/// Encodes an export request.
///
/// # Errors
///
/// Returns an error when JSON serialization fails, which the OTLP types
/// never do in practice.
pub fn encode<T>(request: &T, encoding: ObservabilityEncodingKind) -> Result<Vec<u8>, String>
where
    T: prost::Message + Serialize,
{
    match encoding {
        ObservabilityEncodingKind::OtlpJson => {
            serde_json::to_vec(request).map_err(|err| format!("OTLP JSON: {err}"))
        }
        ObservabilityEncodingKind::OtlpProtobuf => Ok(request.encode_to_vec()),
        // Manifest validation lets only logs destinations ask for records,
        // and logs are encoded by [`logs_body`].
        ObservabilityEncodingKind::Records => {
            Err("the records encoding carries only logs".into())
        }
    }
}

/// Encodes a batch of logs for a destination: a records document for
/// [`ObservabilityEncodingKind::Records`], else an OTLP logs request.
///
/// # Errors
///
/// Returns an error when JSON serialization fails, which never happens in
/// practice.
pub fn logs_body(
    resource: Resource,
    logs: Vec<ScopedLog>,
    encoding: ObservabilityEncodingKind,
) -> Result<Vec<u8>, String> {
    match encoding {
        ObservabilityEncodingKind::Records => crate::records::records_body(&resource, &logs),
        ObservabilityEncodingKind::OtlpJson | ObservabilityEncodingKind::OtlpProtobuf => {
            encode(&logs_request(resource, logs), encoding)
        }
    }
}

/// Bytes `log` adds to a batch in `encoding`, for budgeting.
#[must_use]
pub fn log_size(log: &ScopedLog, encoding: ObservabilityEncodingKind) -> usize {
    match encoding {
        ObservabilityEncodingKind::Records => crate::records::record_size(log),
        ObservabilityEncodingKind::OtlpJson | ObservabilityEncodingKind::OtlpProtobuf => {
            record_size(&log.record, encoding)
        }
    }
}

/// Bytes `record` adds to a batch in `encoding`, for budgeting.
#[must_use]
pub fn record_size<T>(record: &T, encoding: ObservabilityEncodingKind) -> usize
where
    T: prost::Message + Serialize,
{
    match encoding {
        // Only logs travel as records ([`log_size`] sizes them); anything
        // else is sized as OTLP JSON, which is never smaller.
        ObservabilityEncodingKind::OtlpJson | ObservabilityEncodingKind::Records => {
            let mut counter = Counter(0);
            if serde_json::to_writer(&mut counter, record).is_err() {
                return usize::MAX;
            }
            // The comma between records.
            counter.0.saturating_add(1)
        }
        // Field tag plus length prefix around the nested message.
        ObservabilityEncodingKind::OtlpProtobuf => record.encoded_len().saturating_add(6),
    }
}

/// A writer that only counts bytes.
#[derive(Debug, Default)]
pub(crate) struct Counter(usize);

impl Counter {
    /// Bytes written so far.
    pub(crate) fn bytes(&self) -> usize {
        self.0
    }
}

impl std::io::Write for Counter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.saturating_add(buf.len());
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::log_record;
    use crate::settings::Redaction;
    use bookclerk_config::telemetry_tap::TapLog;
    use prost::Message as _;

    /// Two logs in two scopes.
    fn logs() -> Vec<ScopedLog> {
        ["a::x", "b::y", "a::x"]
            .iter()
            .enumerate()
            .map(|(n, target)| {
                log_record(
                    &TapLog {
                        time_unix_nano: u64::try_from(n).unwrap() + 1_700_000_000_000_000_000,
                        level: tracing::Level::INFO,
                        target: (*target).into(),
                        message: format!("line {n}"),
                        fields: vec![],
                        trace_id: Some([0xab; 16]),
                        span_id: Some([0xcd; 8]),
                        plugin: None,
                    },
                    Redaction::Secrets,
                )
            })
            .collect()
    }

    /// The resource every test sends.
    fn base() -> ResourceBase {
        ResourceBase {
            service_version: "1.2.3".into(),
            node_id: "node-1".into(),
            library_id: "lib-1".into(),
            host_name: Some("patrons-laptop".into()),
        }
    }

    #[test]
    fn host_name_is_sent_only_when_asked() {
        let quiet = resource(&base(), &DestinationOptions::default());
        assert!(!quiet.attributes.iter().any(|kv| kv.key == "host.name"));
        assert!(quiet
            .attributes
            .contains(&string_kv("service.name", DEFAULT_SERVICE_NAME)));
        let asked = resource(
            &base(),
            &DestinationOptions {
                host_name: true,
                service_name: Some("library".into()),
                ..DestinationOptions::default()
            },
        );
        assert!(asked
            .attributes
            .contains(&string_kv("host.name", "patrons-laptop")));
        assert!(asked
            .attributes
            .contains(&string_kv("service.name", "library")));
    }

    #[test]
    fn both_encodings_decode_with_the_otlp_definitions() {
        let request = logs_request(resource(&base(), &DestinationOptions::default()), logs());
        assert_eq!(request.resource_logs[0].scope_logs.len(), 2);
        let protobuf = encode(&request, ObservabilityEncodingKind::OtlpProtobuf).unwrap();
        assert_eq!(
            ExportLogsServiceRequest::decode(protobuf.as_slice()).unwrap(),
            request
        );
        let json = encode(&request, ObservabilityEncodingKind::OtlpJson).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&json).unwrap();
        // The OTLP JSON mapping: camelCase, hex ids, 64-bit integers as
        // strings.
        let record = &value["resourceLogs"][0]["scopeLogs"][0]["logRecords"][0];
        assert_eq!(record["traceId"], "ab".repeat(16));
        assert_eq!(record["timeUnixNano"], "1700000000000000000");
        assert_eq!(
            serde_json::from_slice::<ExportLogsServiceRequest>(&json).unwrap(),
            request
        );
    }

    #[test]
    fn record_sizes_bound_the_encoded_batch() {
        for encoding in [
            ObservabilityEncodingKind::OtlpJson,
            ObservabilityEncodingKind::OtlpProtobuf,
        ] {
            let logs = logs();
            let budget: usize = logs
                .iter()
                .map(|log| record_size(&log.record, encoding))
                .sum();
            let request = logs_request(resource(&base(), &DestinationOptions::default()), logs);
            let body = encode(&request, encoding).unwrap();
            // The envelope (resource, scopes) is small and fixed.
            assert!(body.len() <= budget + 1024, "{encoding:?}");
        }
    }

    #[test]
    fn an_environment_is_sent_and_requests_carry_the_resource() {
        let with_env = resource(
            &base(),
            &DestinationOptions {
                environment: Some("staging".into()),
                ..DestinationOptions::default()
            },
        );
        assert!(with_env
            .attributes
            .contains(&string_kv("deployment.environment.name", "staging")));
        let traces = traces_request(with_env.clone(), vec![Span::default()]);
        assert_eq!(traces.resource_spans[0].resource.as_ref(), Some(&with_env));
        assert_eq!(traces.resource_spans[0].scope_spans[0].spans.len(), 1);
        let metrics = metrics_request(
            with_env.clone(),
            ExportMetricsServiceRequest {
                resource_metrics: vec![Default::default(), Default::default()],
            },
        );
        assert!(metrics
            .resource_metrics
            .iter()
            .all(|rm| rm.resource.as_ref() == Some(&with_env)));
        let mut counter = Counter(0);
        std::io::Write::write_all(&mut counter, b"abc").unwrap();
        std::io::Write::flush(&mut counter).unwrap();
        assert_eq!(counter.0, 3);
    }
}
