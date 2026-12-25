//! Tests for the pipeline's lanes, batching and retries.

use super::*;
use crate::plan::RunningDestination;
use crate::settings::{DestinationOptions, ObservabilitySettingsV1};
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
    Plan::resolve(
        &settings,
        encode::ResourceBase::default(),
        |_| {
            Some(RunningDestination {
                key: DestinationKey("inst".into()),
                manifest: ObservabilityManifest {
                    signals: vec![ObservabilitySignalKind::Logs],
                    encoding,
                    temporality: TemporalityKind::Cumulative,
                    histograms: HistogramKind::Explicit,
                    max_batch_bytes: 64 * 1024,
                    max_batch_records: records,
                    max_record_bytes: 4096,
                    flush_interval: 2,
                    store: false,
                },
            })
        },
        &[],
    )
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

#[tokio::test(start_paused = true)]
async fn records_a_partial_success_rejects_are_reported_as_dropped() {
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    script
        .answers
        .lock()
        .unwrap()
        .push_back(Ok(ObservabilityOutcome::Partial(ObservabilityPartial {
            rejected_records: 1,
            message: Some("too old".into()),
        })));
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    pipeline.apply(plan(2, ObservabilityEncodingKind::OtlpProtobuf));
    pipeline.log(line(0, "a"));
    pipeline.log(line(1, "b"));
    settle().await;
    pipeline.log(line(2, "c"));
    pipeline.log(line(3, "d"));
    settle().await;
    {
        let batches = script.batches.lock().unwrap();
        assert_eq!(batches.len(), 2, "a partial success is not sent again");
        assert_eq!(batches[1].dropped_records, Some(1));
    }
    assert_eq!(dropped_total(&pipeline), 1);
}

#[tokio::test(start_paused = true)]
async fn a_retry_that_would_outlive_the_age_limit_drops_the_batch() {
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    script.answers.lock().unwrap().extend((0..5).map(|_| {
        Ok(ObservabilityOutcome::Retry(ObservabilityRetry {
            retry_after_ms: Some(300_000),
            message: None,
        }))
    }));
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    pipeline.apply(plan(1, ObservabilityEncodingKind::OtlpProtobuf));
    pipeline.log(line(0, "late"));
    settle().await;
    for _ in 0..4 {
        tokio::time::advance(Duration::from_secs(300)).await;
        settle().await;
    }
    // Sent at 0, 5 and 10 minutes; a wait to 15 minutes reaches the limit.
    assert_eq!(script.batches.lock().unwrap().len(), 3);
    assert_eq!(dropped_total(&pipeline), 1);
}

/// The `bookclerk.observability.dropped` total in a cumulative collection.
fn dropped_total(pipeline: &Pipeline) -> u64 {
    use opentelemetry_proto::tonic::metrics::v1::{metric::Data, number_data_point::Value};
    let Some(request) = pipeline
        .inner
        .metrics
        .collect(TemporalityKind::Cumulative, HistogramKind::Explicit)
    else {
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

/// A plan from `settings` to one destination `sink` carrying `signals`,
/// with batches of at most `max_batch_bytes` and records of at most
/// `max_record_bytes`.
fn plan_for(
    settings: &str,
    signals: Vec<ObservabilitySignalKind>,
    max_batch_bytes: u32,
    max_record_bytes: u32,
) -> Plan {
    plan_with(
        settings,
        signals,
        HistogramKind::Explicit,
        max_batch_bytes,
        max_record_bytes,
    )
}

/// [`plan_for`] a destination that asks for `histograms`.
fn plan_with(
    settings: &str,
    signals: Vec<ObservabilitySignalKind>,
    histograms: HistogramKind,
    max_batch_bytes: u32,
    max_record_bytes: u32,
) -> Plan {
    let settings: ObservabilitySettingsV1 = serde_json::from_str(settings).unwrap();
    Plan::resolve(
        &settings,
        encode::ResourceBase::default(),
        |_| {
            Some(RunningDestination {
                key: DestinationKey("inst".into()),
                manifest: ObservabilityManifest {
                    signals: signals.clone(),
                    encoding: ObservabilityEncodingKind::OtlpProtobuf,
                    temporality: TemporalityKind::Delta,
                    histograms,
                    max_batch_bytes,
                    max_batch_records: 100,
                    max_record_bytes,
                    flush_interval: 1,
                    store: false,
                },
            })
        },
        &[],
    )
    .0
}

/// Every signal on, to `sink`, with invocation logs and a 10 s metrics
/// interval.
const ALL_SIGNALS: &str = r#"{"enabled":true,"logs":{"destinations":["sink"]},"traces":{"enabled":true,"destinations":["sink"]},"metrics":{"interval":10,"destinations":["sink"]}}"#;

/// The batches the script received for `signal`.
fn batches_of(script: &Script, signal: ObservabilitySignal) -> Vec<ObservabilityBatch> {
    script
        .batches
        .lock()
        .unwrap()
        .iter()
        .filter(|b| b.signal == signal)
        .cloned()
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_destination_that_asks_gets_exponential_histograms() {
    use opentelemetry::KeyValue;
    use opentelemetry_proto::tonic::metrics::v1::metric::Data;
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    // Whether each histogram of the last metrics batch is exponential.
    let mut sent = 0;
    for kind in [HistogramKind::Exponential, HistogramKind::Explicit] {
        let signals = vec![ObservabilitySignalKind::Metrics];
        pipeline.apply(plan_with(ALL_SIGNALS, signals, kind, 64 * 1024, 4096));
        pipeline.span(crate::metrics::tests::finished(
            "http.request",
            vec![
                KeyValue::new("method", "GET"),
                KeyValue::new("route", "/api/works"),
                KeyValue::new("status", 200_i64),
            ],
        ));
        settle().await;
        tokio::time::advance(Duration::from_secs(12)).await;
        settle().await;
        let metrics = batches_of(&script, ObservabilitySignal::Metrics);
        assert!(metrics.len() > sent, "{kind:?}");
        sent = metrics.len();
        let body = metrics[sent - 1].body.as_slice();
        let request = ExportMetricsServiceRequest::decode(body).unwrap();
        let exponential: Vec<bool> = request
            .resource_metrics
            .iter()
            .flat_map(|rm| &rm.scope_metrics)
            .flat_map(|sm| &sm.metrics)
            .filter_map(|m| match &m.data {
                Some(Data::ExponentialHistogram(h)) => {
                    assert_eq!(h.data_points[0].count, 1);
                    Some(true)
                }
                Some(Data::Histogram(h)) => {
                    // Only this interval's: the last one went out exponential.
                    assert_eq!(h.data_points[0].count, 1);
                    Some(false)
                }
                _ => None,
            })
            .collect();
        assert!(!exponential.is_empty());
        let want = kind == HistogramKind::Exponential;
        assert!(exponential.iter().all(|is| *is == want), "{kind:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_finished_request_becomes_an_invocation_log_a_span_and_metrics() {
    use opentelemetry::KeyValue;
    use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    assert!(format!("{pipeline:?}").starts_with("Pipeline"));
    assert!(!pipeline.wants_spans());
    let signals = vec![
        ObservabilitySignalKind::Logs,
        ObservabilitySignalKind::Traces,
        ObservabilitySignalKind::Metrics,
    ];
    pipeline.apply(plan_for(ALL_SIGNALS, signals.clone(), 64 * 1024, 4096));
    // Applying it again keeps the lanes and takes the new limits.
    pipeline.apply(plan_for(ALL_SIGNALS, signals, 64 * 1024, 4096));
    assert!(pipeline.wants_spans());
    pipeline.span(crate::metrics::tests::finished(
        "http.request",
        vec![
            KeyValue::new("method", "GET"),
            KeyValue::new("route", "/api/works"),
            KeyValue::new("status", 200_i64),
        ],
    ));
    pipeline.span(crate::metrics::tests::finished("db.batch", vec![]));
    settle().await;
    tokio::time::advance(Duration::from_secs(2)).await;
    settle().await;
    let logs = batches_of(&script, ObservabilitySignal::Logs);
    assert_eq!(logs.len(), 1);
    assert_eq!(records(&logs[0]), 1);
    let traces = batches_of(&script, ObservabilitySignal::Traces);
    assert_eq!(traces.len(), 1);
    let spans = ExportTraceServiceRequest::decode(traces[0].body.as_slice()).unwrap();
    assert_eq!(spans.resource_spans[0].scope_spans[0].spans.len(), 2);
    assert!(batches_of(&script, ObservabilitySignal::Metrics).is_empty());
    tokio::time::advance(Duration::from_secs(10)).await;
    settle().await;
    let metrics = batches_of(&script, ObservabilitySignal::Metrics);
    assert_eq!(metrics.len(), 1);
    assert_eq!(metrics[0].temporality, MetricsTemporality::Delta);
    let request = ExportMetricsServiceRequest::decode(metrics[0].body.as_slice()).unwrap();
    assert!(data_points(&request) >= 3);
    // Nothing new in the next interval: a delta collection is empty.
    tokio::time::advance(Duration::from_secs(10)).await;
    settle().await;
    assert_eq!(batches_of(&script, ObservabilitySignal::Metrics).len(), 1);
    pipeline.shutdown().await;
    tokio::time::advance(Duration::from_secs(10)).await;
    settle().await;
    assert_eq!(batches_of(&script, ObservabilitySignal::Metrics).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn metrics_too_large_for_one_batch_go_in_pieces() {
    use opentelemetry::KeyValue;
    let spans = || {
        let mut spans: Vec<SpanData> = [("GET", "/a"), ("POST", "/b"), ("PUT", "/c")]
            .into_iter()
            .map(|(method, route)| {
                crate::metrics::tests::finished(
                    "http.request",
                    vec![
                        KeyValue::new("method", method),
                        KeyValue::new("route", route),
                        KeyValue::new("status", 200_i64),
                    ],
                )
            })
            .collect();
        spans.push(crate::metrics::tests::finished(
            "job",
            vec![KeyValue::new("job_kind", "library.scan")],
        ));
        spans
    };
    // The whole interval's size, and its largest single metric's.
    let probe = BuiltInMetrics::new();
    for span in spans() {
        probe.record_span(&span);
    }
    let whole = probe
        .collect(TemporalityKind::Delta, HistogramKind::Explicit)
        .unwrap();
    let size = |request: &ExportMetricsServiceRequest| {
        encode::metrics_request(
            encode::resource(
                &encode::ResourceBase::default(),
                &DestinationOptions::default(),
            ),
            request.clone(),
        )
        .encoded_len()
    };
    let largest = whole.resource_metrics[0].scope_metrics[0]
        .metrics
        .iter()
        .map(|metric| {
            let mut one = whole.clone();
            one.resource_metrics[0].scope_metrics[0].metrics = vec![metric.clone()];
            size(&one)
        })
        .max()
        .unwrap();
    let limit = u32::try_from(largest.max(size(&whole) / 2) + 64).unwrap();
    assert!(limit < u32::try_from(size(&whole)).unwrap());
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    pipeline.apply(plan_for(
        r#"{"enabled":true,"metrics":{"interval":10,"destinations":["sink"]}}"#,
        vec![ObservabilitySignalKind::Metrics],
        limit,
        4096,
    ));
    for span in spans() {
        pipeline.span(span);
    }
    settle().await;
    tokio::time::advance(Duration::from_secs(11)).await;
    settle().await;
    let metrics = batches_of(&script, ObservabilitySignal::Metrics);
    assert!(metrics.len() > 1, "{} batches", metrics.len());
    assert!(metrics
        .iter()
        .all(|b| b.body.len() <= usize::try_from(limit).unwrap()));
}

#[tokio::test(start_paused = true)]
async fn a_sleeping_metrics_destination_is_held_like_any_other() {
    let script = Arc::new(Script::default());
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    pipeline.apply(plan_for(
        r#"{"enabled":true,"metrics":{"interval":10,"destinations":["sink"]}}"#,
        vec![ObservabilitySignalKind::Metrics],
        64 * 1024,
        4096,
    ));
    pipeline.span(crate::metrics::tests::finished(
        "job",
        vec![opentelemetry::KeyValue::new("job_kind", "library.scan")],
    ));
    settle().await;
    tokio::time::advance(Duration::from_secs(11)).await;
    settle().await;
    assert!(batches_of(&script, ObservabilitySignal::Metrics).is_empty());
    tokio::time::advance(Duration::from_secs(61)).await;
    settle().await;
    assert_eq!(batches_of(&script, ObservabilitySignal::Metrics).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_data_point_over_the_record_limit_is_dropped_and_reported() {
    use opentelemetry::KeyValue;
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    pipeline.apply(plan_for(
        r#"{"enabled":true,"metrics":{"interval":10,"destinations":["sink"]}}"#,
        vec![ObservabilitySignalKind::Metrics],
        64 * 1024,
        1024,
    ));
    let long = "X".repeat(4096);
    for method in ["GET", long.as_str()] {
        pipeline.span(crate::metrics::tests::finished(
            "http.request",
            vec![
                KeyValue::new("method", method.to_owned()),
                KeyValue::new("route", "/api/works"),
                KeyValue::new("status", 200_i64),
            ],
        ));
    }
    settle().await;
    tokio::time::advance(Duration::from_secs(11)).await;
    settle().await;
    let metrics = batches_of(&script, ObservabilitySignal::Metrics);
    assert_eq!(metrics.len(), 1);
    let batch = &metrics[0];
    assert!(!batch.body.windows(long.len()).any(|w| w == long.as_bytes()));
    let request = ExportMetricsServiceRequest::decode(batch.body.as_slice()).unwrap();
    assert!(data_points(&request) > 0, "the small points still go");
    assert!(batch.dropped_records.is_some_and(|n| n > 0));
    assert_eq!(batch.dropped_records, Some(dropped_total(&pipeline)));
}

#[tokio::test(start_paused = true)]
async fn a_record_too_large_for_any_batch_is_dropped_and_reported() {
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    pipeline.apply(plan_for(
        r#"{"enabled":true,"logs":{"invocation_logs":false,"destinations":["sink"]},"metrics":{"enabled":false}}"#,
        vec![ObservabilitySignalKind::Logs],
        4097,
        8192,
    ));
    pipeline.log(line(0, &"y".repeat(4090)));
    settle().await;
    tokio::time::advance(Duration::from_secs(2)).await;
    settle().await;
    assert!(script.batches.lock().unwrap().is_empty());
    assert_eq!(dropped_total(&pipeline), 1);
    pipeline.log(line(1, "small"));
    settle().await;
    tokio::time::advance(Duration::from_secs(2)).await;
    settle().await;
    let batches = script.batches.lock().unwrap();
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].dropped_records, Some(1));
}

#[tokio::test(start_paused = true)]
async fn a_refused_record_is_metered_without_a_batch() {
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    pipeline.apply(plan_for(
        r#"{"enabled":true,"logs":{"invocation_logs":false,"destinations":["sink"]},"metrics":{"enabled":false}}"#,
        vec![ObservabilitySignalKind::Logs],
        64 * 1024,
        1024,
    ));
    pipeline.log(line(0, &"z".repeat(2048)));
    settle().await;
    assert!(script.batches.lock().unwrap().is_empty());
    assert_eq!(dropped_total(&pipeline), 1);
    pipeline.log(line(1, "small"));
    settle().await;
    tokio::time::advance(Duration::from_secs(2)).await;
    settle().await;
    let batches = script.batches.lock().unwrap();
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].dropped_records, Some(1));
    drop(batches);
    assert_eq!(dropped_total(&pipeline), 1, "metered once");
}

#[tokio::test(start_paused = true)]
async fn a_full_buffer_drops_its_oldest_records() {
    let script = Arc::new(Script::default());
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    pipeline.apply(plan(100_000, ObservabilityEncodingKind::OtlpProtobuf));
    // Sixteen MiB of lines into an eight MiB buffer, before the lane runs.
    let message = "z".repeat(3900);
    for n in 0..4400 {
        pipeline.log(line(n, &message));
    }
    settle().await;
    tokio::time::advance(Duration::from_secs(61)).await;
    for _ in 0..400 {
        settle().await;
    }
    let batches = script.batches.lock().unwrap();
    let dropped: u64 = batches.iter().filter_map(|b| b.dropped_records).sum();
    assert!(dropped > 1000, "{dropped} dropped");
    assert_eq!(batches[0].first_time_unix_nano, dropped + 1);
}

/// A sender that never answers its first call.
#[derive(Default)]
struct Hangs {
    /// Calls received.
    calls: Mutex<Vec<u32>>,
}

#[async_trait]
impl Sender for Hangs {
    async fn send(
        &self,
        _destination: &DestinationKey,
        batch: ObservabilityBatch,
    ) -> Result<ObservabilityOutcome, PluginError> {
        let first = {
            let mut calls = self.calls.lock().unwrap();
            calls.push(batch.attempt);
            calls.len() == 1
        };
        if first {
            std::future::pending::<()>().await;
        }
        Ok(ObservabilityOutcome::Ok)
    }

    fn is_awake(&self, _destination: &DestinationKey) -> bool {
        true
    }
}

#[tokio::test(start_paused = true)]
async fn a_send_that_never_answers_is_retried_after_the_guard() {
    let sender = Arc::new(Hangs::default());
    let pipeline = Pipeline::start(sender.clone(), encode::ResourceBase::default());
    pipeline.apply(plan(1, ObservabilityEncodingKind::OtlpProtobuf));
    pipeline.log(line(0, "stuck"));
    settle().await;
    tokio::time::advance(SEND_GUARD + Duration::from_secs(1)).await;
    settle().await;
    tokio::time::advance(Duration::from_secs(2)).await;
    settle().await;
    assert_eq!(*sender.calls.lock().unwrap(), vec![1, 2]);
}

#[tokio::test(start_paused = true)]
async fn shutdown_sends_what_sleeping_lanes_hold() {
    let script = Arc::new(Script::default());
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    pipeline.apply(plan(100, ObservabilityEncodingKind::OtlpProtobuf));
    pipeline.log(line(0, "goodbye"));
    settle().await;
    pipeline.shutdown().await;
    assert_eq!(script.batches.lock().unwrap().len(), 1);
    pipeline.log(line(1, "after"));
    settle().await;
    assert_eq!(script.batches.lock().unwrap().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn shutdown_gives_up_after_its_deadline() {
    let sender = Arc::new(Hangs::default());
    let pipeline = Pipeline::start(sender.clone(), encode::ResourceBase::default());
    pipeline.apply(plan(1, ObservabilityEncodingKind::OtlpProtobuf));
    pipeline.log(line(0, "stuck"));
    settle().await;
    tokio::time::timeout(SHUTDOWN_FLUSH * 2, pipeline.shutdown())
        .await
        .unwrap();
}

#[test]
fn signals_and_temporalities_map_to_the_abi() {
    assert_eq!(
        abi_signal(ObservabilitySignalKind::Traces),
        ObservabilitySignal::Traces
    );
    assert_eq!(
        abi_signal(ObservabilitySignalKind::Metrics),
        ObservabilitySignal::Metrics
    );
    assert_eq!(
        abi_temporality(TemporalityKind::Delta),
        MetricsTemporality::Delta
    );
}

#[tokio::test(start_paused = true)]
async fn metrics_batches_keep_the_record_limit() {
    use opentelemetry::KeyValue;
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    let mut plan = plan_for(
        r#"{"enabled":true,"metrics":{"interval":10,"destinations":["sink"]}}"#,
        vec![ObservabilitySignalKind::Metrics],
        64 * 1024,
        4096,
    );
    plan.destinations[0].manifest.max_batch_records = 1;
    pipeline.apply(plan);
    for route in ["/a", "/b", "/c"] {
        pipeline.span(crate::metrics::tests::finished(
            "http.request",
            vec![
                KeyValue::new("method", "GET"),
                KeyValue::new("route", route),
            ],
        ));
    }
    settle().await;
    tokio::time::advance(Duration::from_secs(11)).await;
    for _ in 0..20 {
        settle().await;
    }
    let metrics = batches_of(&script, ObservabilitySignal::Metrics);
    assert!(metrics.len() > 3, "{} batches", metrics.len());
    assert!(metrics.iter().all(|b| b.record_count == 1));
    assert!(
        metrics
            .iter()
            .all(|b| b.first_time_unix_nano > 0 && b.last_time_unix_nano > 0),
        "split pieces keep the collection's time"
    );
    let points: usize = metrics
        .iter()
        .map(|b| data_points(&ExportMetricsServiceRequest::decode(b.body.as_slice()).unwrap()))
        .sum();
    assert_eq!(points, metrics.len());
    assert_eq!(dropped_total(&pipeline), 0);
}

#[test]
fn a_single_point_cannot_be_split() {
    use opentelemetry_proto::tonic::metrics::v1::{
        metric::Data, Gauge, Metric, NumberDataPoint, ResourceMetrics, ScopeMetrics,
    };
    let request = |points: usize| ExportMetricsServiceRequest {
        resource_metrics: vec![ResourceMetrics {
            scope_metrics: vec![ScopeMetrics {
                metrics: vec![Metric {
                    data: Some(Data::Gauge(Gauge {
                        data_points: vec![NumberDataPoint::default(); points],
                    })),
                    ..Metric::default()
                }],
                ..ScopeMetrics::default()
            }],
            ..ResourceMetrics::default()
        }],
    };
    assert_eq!(split_metrics(request(1)).len(), 1);
    let parts = split_metrics(request(3));
    assert_eq!(
        parts.iter().map(data_points).collect::<Vec<_>>(),
        vec![1, 2]
    );
    assert_eq!(
        split_metrics(ExportMetricsServiceRequest::default()).len(),
        1
    );
}

/// The metric names a metrics request carries, sorted.
fn metric_names(request: &ExportMetricsServiceRequest) -> Vec<String> {
    let mut names: Vec<String> = request
        .resource_metrics
        .iter()
        .flat_map(|r| &r.scope_metrics)
        .flat_map(|s| &s.metrics)
        .map(|m| m.name.clone())
        .collect();
    names.sort();
    names
}

#[tokio::test(start_paused = true)]
async fn dataset_points_reach_a_metrics_lane_without_the_built_in_metrics() {
    use bookclerk_config::telemetry_tap::{
        TapAggregation, TapDataPoint, TapDataset, TapDouble, TelemetrySink as _,
    };
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    let only_datasets = r#"{"enabled":true,"traces":{"enabled":true,"destinations":["sink"]},"metrics":{"interval":10,"built_in":false,"destinations":["sink"]}}"#;
    let signals = vec![
        ObservabilitySignalKind::Traces,
        ObservabilitySignalKind::Metrics,
    ];
    pipeline.apply(plan_for(only_datasets, signals.clone(), 64 * 1024, 4096));
    assert!(pipeline.wants_data_points());
    let dataset = Arc::new(TapDataset {
        plugin_id: "libro".into(),
        plugin_key: "libro".into(),
        dataset: "downloads".into(),
        blobs: vec!["format".into()],
        doubles: vec![TapDouble {
            name: "bytes".into(),
            aggregation: TapAggregation::Sum,
            unit: "By".into(),
        }],
    });
    pipeline.data_points(
        &dataset,
        vec![TapDataPoint {
            time_unix_nano: 1,
            blobs: vec![Some("m4b".into())],
            doubles: vec![1024.0],
            index: None,
            sample_interval: 1,
        }],
    );
    // A finished request would feed the built-in metrics, which are off.
    pipeline.span(crate::metrics::tests::finished("http.request", vec![]));
    settle().await;
    tokio::time::advance(Duration::from_secs(10)).await;
    settle().await;
    tokio::time::advance(Duration::from_secs(2)).await;
    settle().await;
    let metrics = batches_of(&script, ObservabilitySignal::Metrics);
    assert_eq!(metrics.len(), 1);
    let request = ExportMetricsServiceRequest::decode(metrics[0].body.as_slice()).unwrap();
    assert_eq!(
        metric_names(&request),
        vec![
            "downloads.bytes".to_owned(),
            "downloads.data_points".to_owned()
        ]
    );
    // With datasets off the binding's points are not wanted.
    let no_datasets =
        r#"{"enabled":true,"metrics":{"interval":10,"datasets":false,"destinations":["sink"]}}"#;
    pipeline.apply(plan_for(no_datasets, signals, 64 * 1024, 4096));
    assert!(!pipeline.wants_data_points());
    pipeline.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn dataset_points_reach_a_local_store_as_written() {
    use bookclerk_config::telemetry_tap::{TapDataPoint, TapDataset, TelemetrySink as _};
    use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    let store = |signals: Vec<ObservabilitySignalKind>| {
        (
            "store".to_string(),
            RunningDestination {
                key: DestinationKey("inst-store".into()),
                manifest: ObservabilityManifest {
                    signals,
                    encoding: ObservabilityEncodingKind::OtlpProtobuf,
                    temporality: TemporalityKind::Cumulative,
                    histograms: HistogramKind::Explicit,
                    max_batch_bytes: 64 * 1024,
                    max_batch_records: 100,
                    max_record_bytes: 4096,
                    flush_interval: 1,
                    store: true,
                },
            },
        )
    };
    let settings: ObservabilitySettingsV1 =
        serde_json::from_str(r#"{"enabled":true,"metrics":{"persist":true,"built_in":false}}"#)
            .unwrap();
    let all = vec![
        ObservabilitySignalKind::Metrics,
        ObservabilitySignalKind::DataPoints,
    ];
    let (plan, _) = Plan::resolve(
        &settings,
        encode::ResourceBase::default(),
        |_| None,
        &[store(all)],
    );
    assert!(plan.destinations[0].data_points);
    pipeline.apply(plan);
    let dataset = Arc::new(TapDataset {
        plugin_id: "libro".into(),
        plugin_key: "pk-libro".into(),
        dataset: "downloads".into(),
        blobs: vec!["store".into(), "format".into()],
        doubles: Vec::new(),
    });
    pipeline.data_points(
        &dataset,
        vec![TapDataPoint {
            time_unix_nano: 7,
            blobs: vec![None, Some("m4b".into())],
            doubles: vec![1024.0],
            index: Some("acct".into()),
            sample_interval: 2,
        }],
    );
    settle().await;
    tokio::time::advance(Duration::from_secs(2)).await;
    settle().await;
    let batches = batches_of(&script, ObservabilitySignal::DataPoints);
    assert_eq!(batches.len(), 1);
    assert_eq!(batches[0].record_count, 1);
    let request = ExportLogsServiceRequest::decode(batches[0].body.as_slice()).unwrap();
    let scope = &request.resource_logs[0].scope_logs[0];
    assert_eq!(scope.scope.as_ref().unwrap().name, "libro");
    let record = &scope.log_records[0];
    assert_eq!(record.event_name, "bookclerk.data_point");
    assert_eq!(record.time_unix_nano, 7);
    let keys: Vec<&str> = record.attributes.iter().map(|kv| kv.key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "bookclerk.plugin",
            "bookclerk.dataset",
            "index1",
            "blob2",
            "double1",
            "_sample_interval"
        ]
    );
    // A store that does not take data points gets none, and neither does
    // one while datasets are off.
    let (plan, _) = Plan::resolve(
        &settings,
        encode::ResourceBase::default(),
        |_| None,
        &[store(vec![ObservabilitySignalKind::Metrics])],
    );
    assert!(!plan.destinations[0].data_points);
    let off: ObservabilitySettingsV1 =
        serde_json::from_str(r#"{"enabled":true,"metrics":{"persist":true,"datasets":false}}"#)
            .unwrap();
    let (plan, _) = Plan::resolve(
        &off,
        encode::ResourceBase::default(),
        |_| None,
        &[store(vec![ObservabilitySignalKind::DataPoints])],
    );
    assert!(plan.destinations.is_empty());
    // A store that takes data points but not metrics still gets them.
    let (plan, _) = Plan::resolve(
        &settings,
        encode::ResourceBase::default(),
        |_| None,
        &[store(vec![ObservabilitySignalKind::DataPoints])],
    );
    assert!(plan.dataset_points && !plan.dataset_metrics);
    pipeline.apply(plan);
    pipeline.data_points(
        &dataset,
        vec![TapDataPoint {
            time_unix_nano: 8,
            blobs: Vec::new(),
            doubles: vec![1.0],
            index: None,
            sample_interval: 1,
        }],
    );
    settle().await;
    tokio::time::advance(Duration::from_secs(2)).await;
    settle().await;
    assert_eq!(
        batches_of(&script, ObservabilitySignal::DataPoints).len(),
        2
    );
    pipeline.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_tail_consumer_gets_each_unit_of_work_with_its_logs_unsampled() {
    use opentelemetry::KeyValue;
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    // Head sampling drops every trace; a tail consumer still sees them all.
    let tail_plan = plan_for(
        r#"{"enabled":true,"head_sampling_rate":0,"tail_consumers":[{"service":"sink"}]}"#,
        vec![ObservabilitySignalKind::Tail],
        64 * 1024,
        4096,
    );
    assert!(tail_plan.sends_tail() && !tail_plan.sends_logs());
    pipeline.apply(tail_plan);
    assert!(pipeline.wants_spans());
    assert!(pipeline.wants_log(&Level::INFO, "bookclerk::test"));
    assert!(!pipeline.wants_log(&Level::DEBUG, "bookclerk::test"));
    let job = crate::metrics::tests::finished("job", vec![KeyValue::new("job_kind", "scan")]);
    let mut logged = line(1, "scanning");
    logged.trace_id = Some(job.span_context.trace_id().to_bytes());
    logged.span_id = Some(job.span_context.span_id().to_bytes());
    pipeline.log(logged);
    pipeline.span(job);
    settle().await;
    tokio::time::advance(Duration::from_secs(2)).await;
    settle().await;
    let tail = batches_of(&script, ObservabilitySignal::Tail);
    assert_eq!(tail.len(), 1);
    assert_eq!(tail[0].encoding, ObservabilityEncoding::Records);
    assert_eq!(tail[0].record_count, 1);
    let items: Vec<bookclerk_plugin_abi::tail::TailItem> =
        serde_json::from_slice(&tail[0].body).unwrap();
    assert_eq!(items[0].event.job_kind.as_deref(), Some("scan"));
    assert_eq!(items[0].logs[0].message, "scanning");
    // No logs lane: nothing else was sent.
    assert!(batches_of(&script, ObservabilitySignal::Logs).is_empty());
}

#[tokio::test(start_paused = true)]
async fn tail_items_batch_as_one_json_array_and_oversized_ones_are_dropped() {
    let script = Arc::new(Script::default());
    script.awake.store(true, Ordering::Relaxed);
    let pipeline = Pipeline::start(script.clone(), encode::ResourceBase::default());
    pipeline.apply(plan_for(
        r#"{"enabled":true,"tail_consumers":[{"service":"sink"}]}"#,
        vec![ObservabilitySignalKind::Tail],
        64 * 1024,
        1024,
    ));
    pipeline.span(crate::metrics::tests::finished("job", vec![]));
    pipeline.span(crate::metrics::tests::finished("event.deliver", vec![]));
    // A route too long for any item of 1 KiB.
    pipeline.span(crate::metrics::tests::finished(
        "http.request",
        vec![opentelemetry::KeyValue::new("route", "r".repeat(2048))],
    ));
    settle().await;
    tokio::time::advance(Duration::from_secs(2)).await;
    settle().await;
    let tail = batches_of(&script, ObservabilitySignal::Tail);
    assert_eq!(tail.len(), 1);
    let items: Vec<serde_json::Value> = serde_json::from_slice(&tail[0].body).unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(dropped_total(&pipeline), 1);
    // The consumer goes away: what was held is dropped.
    pipeline.apply(plan(1, ObservabilityEncodingKind::OtlpJson));
    assert_eq!(pipeline.inner.tail.held_bytes(), 0);
}

#[test]
fn the_tail_signal_maps_to_the_abi() {
    assert_eq!(
        abi_signal(ObservabilitySignalKind::Tail),
        ObservabilitySignal::Tail
    );
    assert_eq!(
        abi_signal(ObservabilitySignalKind::DataPoints),
        ObservabilitySignal::DataPoints
    );
}
