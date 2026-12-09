//! The `otlp` observability destination, as shipped
//! (`observability-otlp`'s committed `modules/`), runs in a jailed workerd
//! isolate and sends the host's telemetry to an OTLP/HTTP receiver this
//! test runs on loopback.
//!
//! - **Through the pipeline**: a log line handed to the daemon's
//!   observability pipeline (`bookclerk-observability`) is batched, encoded
//!   as an OTLP protobuf `ExportLogsServiceRequest`, handed to the plugin
//!   on the host's [`ExternalIntegration`] and posted gzipped, with the
//!   custom preset's Bearer token and the extra header from the sealed
//!   `headers` secret. The receiver decodes the request and finds the line,
//!   its severity and the resource the settings asked for.
//! - **Retry**: a `503` with `Retry-After: 1` makes the pipeline send the
//!   same batch again after the wait, and the second answer delivers it.
//! - **Answers**: a partial success comes back `partial` with the
//!   receiver's count and message, a `401` comes back `failed`, and a signal
//!   the receiver's preset does not take is refused without a request.
//! - The receiver's loopback host is approved the way an operator approves
//!   a private receiver (its host and an operator CIDR); the guest's grant
//!   reaches nothing else.

// Test code: unwrap/expect are the assertions here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

#[path = "native_gateway/harness.rs"]
mod ng_harness;

use std::io::Read as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bookclerk_config::telemetry_tap::{TapLog, TelemetrySink as _};
use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_integrations::Integration;
use bookclerk_observability::{
    DestinationKey, ObservabilitySettingsV1, Pipeline, Plan, ResourceBase, RunningDestination,
    Sender,
};
use bookclerk_plugin_abi::{
    MetricsTemporality, ObservabilityBatch, ObservabilityEncoding, ObservabilityOutcome,
    ObservabilityPartial, ObservabilitySignal, PluginError,
};
use bookclerk_plugin_host::{
    consent_request, discover_plugins, prepared_open_from_resolved, DiscoveredPlugin,
    ExternalIntegration, PluginGrantStore, SessionServices,
};
use bookclerk_plugin_sdk::ExtensibleConfig;
use opentelemetry_proto::tonic::collector::logs::v1::{
    ExportLogsPartialSuccess, ExportLogsServiceRequest, ExportLogsServiceResponse,
};
use opentelemetry_proto::tonic::common::v1::any_value;
use prost::Message as _;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// The plugin's id in `plugin.toml`.
const PLUGIN_ID: &str = "otlp";

/// The instance id the pipeline addresses the destination by.
const INSTANCE: &str = "inst-otlp";

/// The plugin's source directory, holding `plugin.toml` and `modules/`.
fn plugin_source() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../bookclerk-plugins/optional/observability-otlp")
}

/// One request the receiver took.
#[derive(Debug, Clone)]
struct Received {
    /// The request path.
    path: String,
    /// Header names (lower case) and values.
    headers: Vec<(String, String)>,
    /// The body, gunzipped when it was gzipped.
    body: Vec<u8>,
}

impl Received {
    /// The value of header `name`.
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

/// One answer: status, headers and body.
type Answer = (u16, Vec<(String, String)>, Vec<u8>);

/// What the receiver answers, in order; the last answer repeats.
type Answers = Arc<Mutex<Vec<Answer>>>;

/// A loopback OTLP/HTTP receiver.
struct Receiver {
    /// Its port.
    port: u16,
    /// Requests seen.
    seen: Arc<Mutex<Vec<Received>>>,
    /// What it answers next.
    answers: Answers,
}

impl Receiver {
    /// Starts one, answering `200` until told otherwise.
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let answers: Answers = Arc::new(Mutex::new(vec![(200, Vec::new(), Vec::new())]));
        let (seen_task, answers_task) = (seen.clone(), answers.clone());
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let (seen, answers) = (seen_task.clone(), answers_task.clone());
                tokio::spawn(async move {
                    while let Some(request) = read_request(&mut stream).await {
                        seen.lock().unwrap().push(request);
                        let (status, headers, body) = {
                            let mut queue = answers.lock().unwrap();
                            if queue.len() > 1 {
                                queue.remove(0)
                            } else {
                                queue[0].clone()
                            }
                        };
                        let mut head =
                            format!("HTTP/1.1 {status} X\r\ncontent-length: {}\r\n", body.len());
                        for (name, value) in headers {
                            head.push_str(&format!("{name}: {value}\r\n"));
                        }
                        head.push_str("\r\n");
                        let mut out = head.into_bytes();
                        out.extend(body);
                        if stream.write_all(&out).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        Self {
            port,
            seen,
            answers,
        }
    }

    /// Sets the answers, in order.
    fn answer(&self, answers: Vec<Answer>) {
        *self.answers.lock().unwrap() = answers;
    }

    /// Waits until `count` requests arrived, or panics after `limit`.
    async fn wait_for(&self, count: usize, limit: Duration) -> Vec<Received> {
        let start = Instant::now();
        loop {
            let seen = self.seen.lock().unwrap().clone();
            if seen.len() >= count {
                return seen;
            }
            assert!(
                start.elapsed() < limit,
                "the receiver saw {} of {count} requests in {limit:?}",
                seen.len()
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// Reads from `stream` until `rest` holds at least `want` bytes.
async fn fill(stream: &mut tokio::net::TcpStream, rest: &mut Vec<u8>, want: usize) -> Option<()> {
    while rest.len() < want {
        let mut chunk = [0u8; 65536];
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        rest.extend_from_slice(&chunk[..n]);
    }
    Some(())
}

/// Reads one HTTP/1.1 request (content-length or chunked body).
async fn read_request(stream: &mut tokio::net::TcpStream) -> Option<Received> {
    let mut buf = Vec::new();
    let head_end = loop {
        if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        let mut chunk = [0u8; 4096];
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let path = lines.next()?.split(' ').nth(1)?.to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .collect();
    let mut rest = buf[head_end + 4..].to_vec();
    let header = |name: &str| {
        headers
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.clone())
    };
    let raw = if let Some(length) = header("content-length") {
        let length: usize = length.parse().ok()?;
        fill(stream, &mut rest, length).await?;
        rest[..length].to_vec()
    } else if header("transfer-encoding").is_some_and(|v| v.contains("chunked")) {
        let mut body = Vec::new();
        loop {
            while !rest.windows(2).any(|w| w == b"\r\n") {
                let have = rest.len();
                fill(stream, &mut rest, have + 1).await?;
            }
            let at = rest.windows(2).position(|w| w == b"\r\n")?;
            let size =
                usize::from_str_radix(String::from_utf8_lossy(&rest[..at]).trim(), 16).ok()?;
            fill(stream, &mut rest, at + 2 + size + 2).await?;
            body.extend_from_slice(&rest[at + 2..at + 2 + size]);
            rest.drain(..at + 2 + size + 2);
            if size == 0 {
                break body;
            }
        }
    } else {
        Vec::new()
    };
    let gzipped = header("content-encoding").is_some_and(|v| v == "gzip");
    let body = if gzipped {
        let mut out = Vec::new();
        flate2::read::GzDecoder::new(raw.as_slice())
            .read_to_end(&mut out)
            .ok()?;
        out
    } else {
        raw
    };
    Some(Received {
        path,
        headers,
        body,
    })
}

/// One install holding the plugin, approved with loopback as an operator
/// CIDR.
struct Install {
    /// Keeps the files directory alive.
    _files: tempfile::TempDir,
    /// The host configuration.
    config: Config,
}

impl Install {
    /// Installs the shipped plugin and approves what it asks for, plus the
    /// receiver on loopback `port` as the operator approves a private host.
    fn new(port: u16) -> Self {
        let files = tempfile::tempdir().expect("tempdir");
        let paths = Paths::from_files_dir(files.path().to_path_buf());
        let root = paths.files_dir.join("plugins").join(PLUGIN_ID);
        std::fs::create_dir_all(root.join("modules")).expect("install dir");
        let source = plugin_source();
        std::fs::copy(source.join("plugin.toml"), root.join("plugin.toml")).expect("manifest");
        for entry in std::fs::read_dir(source.join("modules")).expect("modules") {
            let path = entry.expect("module").path();
            std::fs::copy(&path, root.join("modules").join(path.file_name().unwrap()))
                .expect("module copy");
        }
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
        let mut grant = consent_request(&plugin.manifest, plugin.plugin_key());
        grant.domains.insert(format!("127.0.0.1:{port}"));
        grant.operator_added_cidrs.insert("127.0.0.1/32".into());
        grant.address_cidrs.insert("127.0.0.1/32".into());
        let mut grants = PluginGrantStore::default();
        grants.upsert(grant);
        grants
            .save(&install.config.paths().files_dir)
            .expect("write plugin-grants.json");
        install
    }

    /// The installed plugin.
    fn plugin(&self) -> DiscoveredPlugin {
        discover_plugins(&self.config)
            .expect("discover")
            .into_iter()
            .find(|found| found.manifest.id == PLUGIN_ID)
            .expect("otlp plugin discovered")
    }

    /// Spawns the plugin as a deployed integration with these settings.
    async fn spawn(&self, settings: &Value, secrets: &Value) -> ExternalIntegration {
        tokio::time::timeout(
            ng_harness::SPAWN_TIMEOUT,
            ExternalIntegration::spawn_prepared(
                &self.plugin(),
                &self.config,
                SessionServices::default(),
                prepared_open_from_resolved(
                    ExtensibleConfig::json(settings),
                    ExtensibleConfig::json(secrets),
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

/// The pipeline's bridge to the one running instance, as the daemon's.
struct OneDestination(Arc<ExternalIntegration>);

#[async_trait]
impl Sender for OneDestination {
    async fn send(
        &self,
        destination: &DestinationKey,
        batch: ObservabilityBatch,
    ) -> Result<ObservabilityOutcome, PluginError> {
        assert_eq!(destination.0, INSTANCE);
        self.0
            .observability_send(batch)
            .await
            .unwrap_or_else(|err| Err(PluginError::unavailable(err.to_string())))
    }

    fn is_awake(&self, _destination: &DestinationKey) -> bool {
        true
    }
}

/// A pipeline sending logs to the instance, as `settings` would plan it.
fn pipeline(integration: &Arc<ExternalIntegration>) -> Pipeline {
    let resource = ResourceBase {
        service_version: "9.9.9".into(),
        node_id: "node-1".into(),
        library_id: "lib-1".into(),
        host_name: None,
    };
    let settings: ObservabilitySettingsV1 = serde_json::from_value(json!({
        "enabled": true,
        "logs": { "destinations": ["otlp"], "invocation_logs": false },
        "metrics": { "enabled": false },
        "destinations": { "otlp": { "service_name": "riverside" } },
    }))
    .expect("settings");
    settings.validate().expect("valid settings");
    let manifest = integration
        .observability_destination()
        .expect("an approved destination");
    let (plan, notes) = Plan::resolve(
        &settings,
        resource.clone(),
        |name| {
            (name == "otlp").then(|| RunningDestination {
                key: DestinationKey(INSTANCE.into()),
                manifest: manifest.clone(),
            })
        },
        &[],
    );
    assert!(notes.is_empty(), "{notes:?}");
    let pipeline = Pipeline::start(Arc::new(OneDestination(integration.clone())), resource);
    pipeline.apply(plan);
    pipeline
}

/// A log line as the tap copies it.
fn line(message: &str) -> TapLog {
    TapLog {
        time_unix_nano: 1_765_000_000_000_000_000,
        level: tracing::Level::WARN,
        target: "bookclerk_library::jobs".into(),
        message: message.into(),
        fields: vec![("job".into(), "scan".into())],
        trace_id: None,
        span_id: None,
        plugin: None,
    }
}

/// The log bodies in one decoded request.
fn bodies(request: &ExportLogsServiceRequest) -> Vec<String> {
    request
        .resource_logs
        .iter()
        .flat_map(|r| &r.scope_logs)
        .flat_map(|s| &s.log_records)
        .filter_map(|r| match r.body.as_ref()?.value.as_ref()? {
            any_value::Value::StringValue(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// A logs batch with `body`, for direct calls.
fn batch(signal: ObservabilitySignal, body: Vec<u8>) -> ObservabilityBatch {
    ObservabilityBatch {
        signal,
        encoding: ObservabilityEncoding::OtlpProtobuf,
        body,
        record_count: 1,
        attempt: 1,
        temporality: MetricsTemporality::Cumulative,
        ..Default::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_otlp_destination_delivers_through_the_pipeline() {
    let receiver = Receiver::start().await;
    let install = Install::new(receiver.port);
    let settings =
        json!({ "preset": "custom", "endpoint": format!("http://127.0.0.1:{}", receiver.port) });
    let secrets = json!({ "token": "t0ken", "headers": "X-Scope-OrgID: riverside" });
    let integration = Arc::new(install.spawn(&settings, &secrets).await);
    let pipeline = pipeline(&integration);

    // First answer asks for a retry after a second; the second takes it.
    receiver.answer(vec![
        (503, vec![("retry-after".into(), "1".into())], Vec::new()),
        (200, Vec::new(), Vec::new()),
    ]);
    pipeline.log(line("the scan finished with 2 warnings"));
    // The logs lane closes its batch within the manifest's flush interval
    // (10 s); the retry waits the receiver's second.
    let seen = receiver.wait_for(2, Duration::from_secs(40)).await;
    pipeline.shutdown().await;

    let [first, second] = [&seen[0], &seen[1]];
    assert_eq!(first.path, "/v1/logs");
    assert_eq!(first.body, second.body, "the retry resends the same batch");
    for request in [first, second] {
        assert_eq!(request.header("authorization"), Some("Bearer t0ken"));
        assert_eq!(request.header("x-scope-orgid"), Some("riverside"));
        assert_eq!(
            request.header("content-type"),
            Some("application/x-protobuf")
        );
        assert_eq!(request.header("content-encoding"), Some("gzip"));
        // The host's egress sets its own User-Agent over the plugin's.
        assert!(request.header("user-agent").is_some());
    }
    let request = ExportLogsServiceRequest::decode(second.body.as_slice()).expect("OTLP logs");
    assert_eq!(bodies(&request), ["the scan finished with 2 warnings"]);
    let resource = request.resource_logs[0]
        .resource
        .as_ref()
        .expect("resource");
    let service = resource
        .attributes
        .iter()
        .find(|kv| kv.key == "service.name")
        .and_then(|kv| kv.value.as_ref()?.value.as_ref());
    assert_eq!(
        service,
        Some(&any_value::Value::StringValue("riverside".into()))
    );
    let record = &request.resource_logs[0].scope_logs[0].log_records[0];
    assert_eq!(record.severity_text, "WARN");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_otlp_destination_maps_the_receivers_answers() {
    let receiver = Receiver::start().await;
    let install = Install::new(receiver.port);
    let settings = json!({
        "preset": "custom",
        "endpoint": format!("http://127.0.0.1:{}/otlp", receiver.port),
        "gzip": false,
    });
    let integration = install.spawn(&settings, &json!({})).await;
    let send = |signal, body: &[u8]| {
        let call = integration.observability_send(batch(signal, body.to_vec()));
        async move {
            tokio::time::timeout(ng_harness::RPC_TIMEOUT, call)
                .await
                .unwrap_or_else(|_| ng_harness::fail_deadline("send timed out"))
                .expect("the call ran")
        }
    };

    let partial = ExportLogsServiceResponse {
        partial_success: Some(ExportLogsPartialSuccess {
            rejected_log_records: 2,
            error_message: "too old".into(),
        }),
    };
    receiver.answer(vec![(
        200,
        vec![("content-type".into(), "application/x-protobuf".into())],
        partial.encode_to_vec(),
    )]);
    assert_eq!(
        send(ObservabilitySignal::Logs, b"raw").await,
        Ok(ObservabilityOutcome::Partial(ObservabilityPartial {
            rejected_records: 2,
            message: Some("too old".into()),
        }))
    );
    let seen = receiver.wait_for(1, Duration::from_secs(5)).await;
    assert_eq!(seen[0].path, "/otlp/v1/logs");
    assert_eq!(seen[0].body, b"raw", "gzip off sends the body as is");
    assert_eq!(seen[0].header("authorization"), None, "no token, no header");

    receiver.answer(vec![(
        401,
        vec![("content-type".into(), "text/plain".into())],
        b"bad key".to_vec(),
    )]);
    assert_eq!(
        send(ObservabilitySignal::Traces, b"raw").await,
        Ok(ObservabilityOutcome::Failed("HTTP 401: bad key".into()))
    );

    // A preset that does not take a signal refuses it without a request.
    let prometheus = install
        .spawn(
            &json!({ "preset": "prometheus", "endpoint": format!("http://127.0.0.1:{}", receiver.port) }),
            &json!({}),
        )
        .await;
    let before = receiver.seen.lock().unwrap().len();
    let refused = prometheus
        .observability_send(batch(ObservabilitySignal::Logs, b"raw".to_vec()))
        .await
        .expect("the call ran");
    assert!(
        matches!(&refused, Ok(ObservabilityOutcome::Failed(message)) if message.contains("does not take logs")),
        "{refused:?}"
    );
    assert_eq!(receiver.seen.lock().unwrap().len(), before);
}

/// The deployment health probe asks the destination's own `health`, so an
/// instance missing its endpoint is reported, and a configured one passes
/// without a request.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_health_probe_checks_the_destinations_settings() {
    let receiver = Receiver::start().await;
    let install = Install::new(receiver.port);
    let unset = install
        .spawn(&json!({ "preset": "custom" }), &json!({}))
        .await;
    let err = unset
        .check_health()
        .await
        .expect_err("a destination with no endpoint is not healthy");
    assert!(err.to_string().contains("endpoint"), "{err}");
    let set = install
        .spawn(
            &json!({ "preset": "custom", "endpoint": format!("http://127.0.0.1:{}", receiver.port) }),
            &json!({}),
        )
        .await;
    set.check_health()
        .await
        .expect("a configured destination is healthy");
    assert!(
        receiver.seen.lock().unwrap().is_empty(),
        "a probe never sends"
    );
}
