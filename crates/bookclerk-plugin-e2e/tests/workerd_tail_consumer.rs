//! A tail consumer (`tests/fixtures/tail-consumer`) runs in a jailed
//! workerd isolate and receives the host's finished units of work.
//!
//! - **Through the pipeline**: a log line recorded inside a job, an error
//!   logged in a span nested under it, and the job's end reach the daemon's
//!   observability pipeline (`bookclerk-observability`), which groups the
//!   lines with the job, batches the tail item as a JSON array and hands it
//!   to the plugin's `tail` handler on the host's [`ExternalIntegration`].
//!   The fixture reads the batch with the SDK's `parseTailItems` and
//!   answers with a summary of each item, which the test checks.
//! - **Grants**: a signal the plugin does not carry is refused by the host
//!   before the plugin is called.

// Test code: unwrap/expect are the assertions here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

#[path = "native_gateway/harness.rs"]
mod ng_harness;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use async_trait::async_trait;
use bookclerk_config::telemetry_tap::{TapLog, TelemetrySink as _};
use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_integrations::Integration;
use bookclerk_observability::{
    DestinationKey, ObservabilitySettingsV1, Pipeline, Plan, ResourceBase, RunningDestination,
    Sender,
};
use bookclerk_plugin_abi::{
    ObservabilityBatch, ObservabilityEncoding, ObservabilityOutcome, ObservabilityPartial,
    ObservabilitySignal, PluginError, PluginErrorCode,
};
use bookclerk_plugin_host::{
    consent_request, discover_plugins, prepared_open_from_resolved, DiscoveredPlugin,
    ExternalIntegration, PluginGrantStore, SessionServices,
};
use bookclerk_plugin_sdk::ExtensibleConfig;
use opentelemetry::trace::{
    SpanContext, SpanId, SpanKind, Status, TraceFlags, TraceId, TraceState,
};
use opentelemetry::{InstrumentationScope, KeyValue};
use opentelemetry_sdk::trace::{SpanData, SpanEvents, SpanLinks};
use serde_json::{json, Value};

/// The fixture's id in `plugin.toml`.
const PLUGIN_ID: &str = "tail_probe";

/// The instance id the pipeline addresses the consumer by.
const INSTANCE: &str = "inst-tail";

/// The trace every span and line of the test belongs to.
const TRACE: [u8; 16] = [0x4b; 16];

/// The fixture's directory, holding `plugin.toml` and `modules/`.
fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tail-consumer")
}

/// One install holding the fixture with its declared grant approved.
struct Install {
    /// Keeps the files directory alive.
    _files: tempfile::TempDir,
    /// The host configuration.
    config: Config,
}

impl Install {
    /// Installs the fixture and approves what it asks for.
    fn new() -> Self {
        let files = tempfile::tempdir().expect("tempdir");
        let paths = Paths::from_files_dir(files.path().to_path_buf());
        let root = paths.files_dir.join("plugins").join(PLUGIN_ID);
        std::fs::create_dir_all(root.join("modules")).expect("install dir");
        let source = fixture();
        std::fs::copy(source.join("plugin.toml"), root.join("plugin.toml")).expect("manifest");
        std::fs::copy(
            source.join("modules/index.js"),
            root.join("modules/index.js"),
        )
        .expect("module");
        let mut config = Config {
            paths: Some(paths),
            ..Default::default()
        };
        config.plugins.isolation = Isolation::Required;
        let install = Self {
            _files: files,
            config,
        };
        let plugin = install.plugin();
        let mut grants = PluginGrantStore::default();
        grants.upsert(consent_request(&plugin.manifest, plugin.plugin_key()));
        grants
            .save(&install.config.paths().files_dir)
            .expect("write plugin-grants.json");
        install
    }

    /// The installed fixture.
    fn plugin(&self) -> DiscoveredPlugin {
        discover_plugins(&self.config)
            .expect("discover")
            .into_iter()
            .find(|found| found.manifest.id == PLUGIN_ID)
            .expect("tail fixture discovered")
    }

    /// Spawns the fixture as a deployed integration.
    async fn spawn(&self) -> ExternalIntegration {
        tokio::time::timeout(
            ng_harness::SPAWN_TIMEOUT,
            ExternalIntegration::spawn_prepared(
                &self.plugin(),
                &self.config,
                SessionServices::default(),
                prepared_open_from_resolved(
                    ExtensibleConfig::json(&json!({})),
                    ExtensibleConfig::json(&json!({})),
                    0,
                ),
                false,
            ),
        )
        .await
        .unwrap_or_else(|_| ng_harness::fail_deadline("spawn timed out"))
        .unwrap_or_else(|err| panic!("spawn through the workerd front door failed: {err}"))
    }
}

/// The pipeline's bridge to the one running instance, keeping each answer.
struct Recording {
    /// The instance.
    integration: Arc<ExternalIntegration>,
    /// The batches sent and their answers.
    answers: Mutex<
        Vec<(
            ObservabilityBatch,
            Result<ObservabilityOutcome, PluginError>,
        )>,
    >,
}

#[async_trait]
impl Sender for Recording {
    async fn send(
        &self,
        destination: &DestinationKey,
        batch: ObservabilityBatch,
    ) -> Result<ObservabilityOutcome, PluginError> {
        assert_eq!(destination.0, INSTANCE);
        let answer = self
            .integration
            .observability_send(batch.clone())
            .await
            .unwrap_or_else(|err| Err(PluginError::unavailable(err.to_string())));
        self.answers.lock().unwrap().push((batch, answer.clone()));
        answer
    }

    fn is_awake(&self, _destination: &DestinationKey) -> bool {
        true
    }
}

/// A finished span `name` with id `id` under `parent` (`0` for a root).
fn span(name: &'static str, id: u8, parent: u8, attributes: Vec<KeyValue>) -> SpanData {
    let start = SystemTime::now();
    SpanData {
        span_context: SpanContext::new(
            TraceId::from_bytes(TRACE),
            SpanId::from_bytes([id; 8]),
            TraceFlags::SAMPLED,
            false,
            TraceState::default(),
        ),
        parent_span_id: if parent == 0 {
            SpanId::INVALID
        } else {
            SpanId::from_bytes([parent; 8])
        },
        parent_span_is_remote: false,
        span_kind: SpanKind::Internal,
        name: name.into(),
        start_time: start,
        end_time: start + Duration::from_millis(40),
        attributes,
        dropped_attributes_count: 0,
        events: SpanEvents::default(),
        links: SpanLinks::default(),
        status: Status::Unset,
        instrumentation_scope: InstrumentationScope::builder("test").build(),
    }
}

/// A line at `level` recorded in span `id`.
fn line(id: u8, level: tracing::Level, message: &str, fields: Vec<(String, String)>) -> TapLog {
    TapLog {
        time_unix_nano: 1_765_000_000_000_000_000,
        level,
        target: "bookclerk_library::jobs".into(),
        message: message.into(),
        fields,
        trace_id: Some(TRACE),
        span_id: Some([id; 8]),
        plugin: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tail_consumer_receives_finished_work_with_its_logs() {
    let install = Install::new();
    let integration = Arc::new(install.spawn().await);
    let manifest = integration
        .observability_destination()
        .expect("an approved destination");
    let settings: ObservabilitySettingsV1 = serde_json::from_value(json!({
        "enabled": true,
        // Sampling and the logs signal do not apply to tail consumers.
        "head_sampling_rate": 0.0,
        "logs": { "enabled": false },
        "tail_consumers": [{ "service": "tail_probe" }],
    }))
    .expect("settings");
    settings.validate().expect("valid settings");
    let (plan, notes) = Plan::resolve(
        &settings,
        ResourceBase::default(),
        |name| {
            (name == PLUGIN_ID).then(|| RunningDestination {
                key: DestinationKey(INSTANCE.into()),
                manifest: manifest.clone(),
            })
        },
        &[],
    );
    assert!(notes.is_empty(), "{notes:?}");
    let sender = Arc::new(Recording {
        integration: integration.clone(),
        answers: Mutex::new(Vec::new()),
    });
    let pipeline = Pipeline::start(sender.clone(), ResourceBase::default());
    pipeline.apply(plan);

    // job (1) > db.batch (2): a line in each, the second an error.
    pipeline.log(line(1, tracing::Level::INFO, "scan started", Vec::new()));
    pipeline.log(line(
        2,
        tracing::Level::ERROR,
        "lookup failed",
        vec![("error.type".into(), "DbError".into())],
    ));
    pipeline.span(span("db.batch", 2, 1, Vec::new()));
    pipeline.span(span(
        "job",
        1,
        0,
        vec![KeyValue::new("job_kind", "library.scan")],
    ));

    let start = Instant::now();
    let (batch, answer) = loop {
        if let Some(first) = sender.answers.lock().unwrap().first().cloned() {
            break first;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "no tail batch reached the consumer"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    pipeline.shutdown().await;
    assert_eq!(batch.signal, ObservabilitySignal::Tail);
    assert_eq!(batch.encoding, ObservabilityEncoding::Records);
    let Ok(ObservabilityOutcome::Partial(ObservabilityPartial {
        rejected_records: 0,
        message: Some(summary),
    })) = answer
    else {
        panic!("the fixture answers with a summary: {answer:?}");
    };
    let summary: Value = serde_json::from_str(&summary).expect("summary");
    assert_eq!(
        summary,
        json!([{
            "script": bookclerk_plugin_abi::tail::TAIL_HOST_SCRIPT_NAME,
            "kind": "job",
            "job": "library.scan",
            "outcome": "ok",
            "logs": ["scan started", "lookup failed"],
            "exceptions": ["DbError"],
        }])
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_signal_the_consumer_does_not_carry_is_refused_by_the_host() {
    let install = Install::new();
    let integration = install.spawn().await;
    let refused = integration
        .observability_send(ObservabilityBatch {
            signal: ObservabilitySignal::Logs,
            body: b"{}".to_vec(),
            record_count: 1,
            attempt: 1,
            ..Default::default()
        })
        .await
        .expect("the call ran")
        .expect_err("logs are not granted");
    assert_eq!(refused.code, PluginErrorCode::Forbidden);
    let summary = integration
        .observability_send(ObservabilityBatch {
            signal: ObservabilitySignal::Tail,
            encoding: ObservabilityEncoding::Records,
            body: b"[]".to_vec(),
            record_count: 0,
            attempt: 1,
            ..Default::default()
        })
        .await
        .expect("the call ran");
    assert_eq!(
        summary,
        Ok(ObservabilityOutcome::Partial(ObservabilityPartial {
            rejected_records: 0,
            message: Some("[]".into()),
        }))
    );
}
