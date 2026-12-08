//! Tests for the pipeline's lanes, batching and retries.

use super::*;
use crate::plan::RunningDestination;
use crate::settings::ObservabilitySettingsV1;
use bookclerk_plugin_abi::{ObservabilityPartial, ObservabilityRetry};
use bookclerk_plugin_manifest::ObservabilityManifest;
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use prost::Message as _;

/// A sender that records batches and answers from a script.
#[derive(Default)]
struct Script {
    /// Batches received.
    batches: Mutex<Vec<ObservabilityBatch>>,
    /// Answers, first to last; `Ok` once they run out.
    answers: Mutex<VecDeque<Result<ObservabilityOutcome, PluginError>>>,
    /// Whether the destination is awake.
    awake: AtomicBool,
}

#[async_trait]
impl Sender for Script {
    async fn send(
        &self,
        _destination: &DestinationKey,
        batch: ObservabilityBatch,
    ) -> Result<ObservabilityOutcome, PluginError> {
        self.batches.lock().unwrap().push(batch);
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Ok(ObservabilityOutcome::Ok))
    }

    fn is_awake(&self, _destination: &DestinationKey) -> bool {
        self.awake.load(Ordering::Relaxed)
    }
}

/// A logs-only plan to `sink`, with `records` per batch and a 2 s flush.
fn plan(records: u32, encoding: ObservabilityEncodingKind) -> Plan {
    let settings: ObservabilitySettingsV1 = serde_json::from_str(
        r#"{"enabled":true,"logs":{"invocation_logs":false,"destinations":["sink"]},"metrics":{"enabled":false}}"#,
    )
    .unwrap();
    Plan::resolve(&settings, encode::ResourceBase::default(), |_| {
        Some(RunningDestination {
            key: DestinationKey("inst".into()),
            manifest: ObservabilityManifest {
                signals: vec![ObservabilitySignalKind::Logs],
                encoding,
                temporality: TemporalityKind::Cumulative,
                max_batch_bytes: 64 * 1024,
                max_batch_records: records,
                max_record_bytes: 4096,
                flush_interval: 2,
            },
        })
    })
    .0
}

/// A tapped INFO line.
fn line(n: usize, message: &str) -> TapLog {
    TapLog {
        time_unix_nano: u64::try_from(n).unwrap() + 1,
        level: Level::INFO,
        target: "bookclerk::test".into(),
        message: message.into(),
        fields: Vec::new(),
        trace_id: None,
        span_id: None,
        plugin: None,
    }
}

/// Lets the lane tasks run until they wait again.
async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

/// The records in a protobuf logs batch.
fn records(batch: &ObservabilityBatch) -> usize {
    ExportLogsServiceRequest::decode(batch.body.as_slice())
        .unwrap()
        .resource_logs[0]
        .scope_logs
        .iter()
        .map(|s| s.log_records.len())
        .sum()
}

#[tokio::test(start_paused = true)]
async fn a_full_batch_goes_at_once_and_the_rest_after_the_flush_interval() {
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    pipeline.apply(plan(3, ObservabilityEncodingKind::OtlpProtobuf));
    assert!(pipeline.wants_log(&Level::INFO, "bookclerk::test"));
    assert!(!pipeline.wants_log(&Level::DEBUG, "bookclerk::test"));
    for n in 0..4 {
        pipeline.log(line(n, "hello"));
    }
    settle().await;
    {
        let batches = script.batches.lock().unwrap();
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].record_count, 3);
        assert_eq!(records(&batches[0]), 3);
        assert_eq!(batches[0].first_time_unix_nano, 1);
        assert_eq!(batches[0].last_time_unix_nano, 3);
        assert_eq!(batches[0].encoding, ObservabilityEncoding::OtlpProtobuf);
    }
    tokio::time::advance(Duration::from_secs(3)).await;
    settle().await;
    assert_eq!(script.batches.lock().unwrap().len(), 2);
}

#[tokio::test(start_paused = true)]
async fn a_sleeping_destination_gets_its_batch_after_a_minute() {
    let script = Arc::new(Script::default());
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    pipeline.apply(plan(100, ObservabilityEncodingKind::OtlpJson));
    pipeline.log(line(0, "quiet"));
    settle().await;
    tokio::time::advance(Duration::from_secs(30)).await;
    settle().await;
    assert!(script.batches.lock().unwrap().is_empty());
    tokio::time::advance(Duration::from_secs(31)).await;
    settle().await;
    let batches = script.batches.lock().unwrap();
    assert_eq!(batches.len(), 1);
    let json: serde_json::Value = serde_json::from_slice(&batches[0].body).unwrap();
    assert!(
        json["resourceLogs"][0]["scopeLogs"][0]["logRecords"][0]["body"]["stringValue"]
            .as_str()
            .is_some_and(|body| body == "quiet")
    );
}

#[tokio::test(start_paused = true)]
async fn retries_resend_the_same_batch_and_partials_are_not_retried() {
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    script.answers.lock().unwrap().extend([
        Ok(ObservabilityOutcome::Retry(ObservabilityRetry {
            retry_after_ms: Some(2_000),
            message: None,
        })),
        Err(PluginError::unavailable("down")),
        Ok(ObservabilityOutcome::Partial(ObservabilityPartial {
            rejected_records: 1,
            message: Some("bad".into()),
        })),
    ]);
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    pipeline.apply(plan(1, ObservabilityEncodingKind::OtlpProtobuf));
    pipeline.log(line(0, "once"));
    settle().await;
    tokio::time::advance(Duration::from_secs(2)).await;
    settle().await;
    tokio::time::advance(Duration::from_secs(2)).await;
    settle().await;
    let batches = script.batches.lock().unwrap();
    let attempts: Vec<u32> = batches.iter().map(|b| b.attempt).collect();
    assert_eq!(attempts, vec![1, 2, 3]);
    assert!(batches.windows(2).all(|w| w[0].body == w[1].body));
}

#[tokio::test(start_paused = true)]
async fn a_failed_batch_is_reported_as_dropped_in_the_next_one() {
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    script
        .answers
        .lock()
        .unwrap()
        .push_back(Ok(ObservabilityOutcome::Failed("no".into())));
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    pipeline.apply(plan(2, ObservabilityEncodingKind::OtlpProtobuf));
    pipeline.log(line(0, "a"));
    pipeline.log(line(1, "b"));
    settle().await;
    pipeline.log(line(2, &"x".repeat(5000)));
    pipeline.log(line(3, "c"));
    pipeline.log(line(4, "d"));
    settle().await;
    let batches = script.batches.lock().unwrap();
    assert_eq!(batches.len(), 2);
    assert_eq!(batches[0].dropped_records, None);
    // Two lost with the failed batch, one too large to queue.
    assert_eq!(batches[1].dropped_records, Some(3));
}

/// The `bookclerk.observability.dropped` total in a cumulative collection.
fn dropped_total(pipeline: &Pipeline) -> u64 {
    use opentelemetry_proto::tonic::metrics::v1::{metric::Data, number_data_point::Value};
    let Some(request) = pipeline.inner.metrics.collect(TemporalityKind::Cumulative) else {
        return 0;
    };
    request
        .resource_metrics
        .iter()
        .flat_map(|rm| &rm.scope_metrics)
        .flat_map(|sm| &sm.metrics)
        .filter(|m| m.name == "bookclerk.observability.dropped")
        .filter_map(|m| match &m.data {
            Some(Data::Sum(sum)) => Some(sum.data_points.iter()),
            _ => None,
        })
        .flatten()
        .map(|point| match point.value {
            Some(Value::AsInt(v)) => u64::try_from(v).unwrap_or(0),
            Some(Value::AsDouble(_)) | None => 0,
        })
        .sum()
}

#[tokio::test(start_paused = true)]
async fn each_lost_record_is_metered_once() {
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    script
        .answers
        .lock()
        .unwrap()
        .push_back(Ok(ObservabilityOutcome::Failed("no".into())));
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    pipeline.apply(plan(2, ObservabilityEncodingKind::OtlpProtobuf));
    pipeline.log(line(0, "a"));
    pipeline.log(line(1, "b"));
    settle().await;
    pipeline.log(line(2, &"x".repeat(5000)));
    pipeline.log(line(3, "c"));
    pipeline.log(line(4, "d"));
    settle().await;
    pipeline.log(line(5, "e"));
    pipeline.log(line(6, "f"));
    settle().await;
    assert_eq!(script.batches.lock().unwrap().len(), 3);
    // Two with the failed batch and one too large: three, not five.
    assert_eq!(dropped_total(&pipeline), 3);
}

#[tokio::test(start_paused = true)]
async fn a_retired_destination_still_sends_what_it_holds() {
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    pipeline.apply(plan(100, ObservabilityEncodingKind::OtlpProtobuf));
    pipeline.log(line(0, "last words"));
    pipeline.apply(Plan::off(encode::ResourceBase::default()));
    settle().await;
    assert_eq!(script.batches.lock().unwrap().len(), 1);
    assert!(!pipeline.wants_log(&Level::ERROR, "bookclerk::test"));
    pipeline.log(line(1, "unheard"));
    settle().await;
    assert_eq!(script.batches.lock().unwrap().len(), 1);
}

#[test]
fn split_metrics_halves_by_metric() {
    use opentelemetry_proto::tonic::metrics::v1::{Metric, ResourceMetrics, ScopeMetrics};
    let metric = |name: &str| Metric {
        name: name.into(),
        ..Metric::default()
    };
    let request = ExportMetricsServiceRequest {
        resource_metrics: vec![ResourceMetrics {
            resource: None,
            scope_metrics: vec![ScopeMetrics {
                scope: None,
                metrics: vec![metric("a"), metric("b"), metric("c")],
                schema_url: String::new(),
            }],
            schema_url: String::new(),
        }],
    };
    let parts = split_metrics(request);
    let names: Vec<Vec<String>> = parts
        .iter()
        .map(|p| {
            p.resource_metrics[0].scope_metrics[0]
                .metrics
                .iter()
                .map(|m| m.name.clone())
                .collect()
        })
        .collect();
    assert_eq!(
        names,
        vec![vec!["a".to_string()], vec!["b".into(), "c".into()]]
    );
}

#[test]
fn backoff_doubles_to_a_minute() {
    assert_eq!(backoff(1), Duration::from_secs(1));
    assert_eq!(backoff(3), Duration::from_secs(4));
    assert_eq!(backoff(30), Duration::from_secs(60));
}
