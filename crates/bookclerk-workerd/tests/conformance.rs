//! Identical contract vectors against three backends.
//!
//! 1. Workerd author class (fixtures `stream`, `storefront`, `events`, `dbadapter`)
//! 2. Workerd control plane → typed Cap'n Proto passthrough to a native guest
//!    (`local`, `sqlite`, Echo, and the `bookclerk-workerd-native-fixture` bin)
//! 3. Direct Cap'n Proto (diagnostic transport) to the same native guests
//!
//! Storage, events, storefront + CLI, jobs, the database adapter, and
//! nullable `Entrypoints` (absent families stay null) each run on every path
//! their fixtures support; the storefront and job vectors are shared functions
//! so the three transports cannot drift apart.
//!
//! Capability-surface, network fetch/TCP, provenance, and grant-revision
//! vectors live with the host (`bookclerk-plugin-host`,
//! `bookclerk-plugin-catalog`) and the workerd connect gateway; this file
//! keeps the guest-visible ABI honest across the three transports.
//!
//! Never set `BOOKCLERK_SKIP_WORKERD`. CI must ship `target/debug/workerd`.

// Test code: unwrap/expect and plain casts are fine here.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::expect_used,
    clippy::unwrap_used
)]

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use std::sync::{Arc, Mutex};

use bookclerk_plugin_abi::{
    connect_plugin, AdapterExecuteRequest, BindingValues, ByteRange, Cancellation,
    CatalogDetailParams, CliArg, CliInvokeParams, ContentSource, CopyResult, Database,
    DbCapabilities, DbColumn, DbPlanStatementKind, DbResultSelection, DbRow, DbTiming, DbType,
    DbValue, Destination, DestinationClient, DomainEvent, Entrypoint, EventConsumer,
    EventConsumerClient, EventPublisher, EventReadPage, EventReadRequest, EventResult,
    ExecuteReply, ExecuteRequest, ExecuteStreamFrame, ExecuteStreamLimits, GuestDatabase,
    GuestReceiptPersist, HostBindings, Invocation, JobInvocation, JobOutcome, ListOptions,
    ListPage, LoginParams, ObjectMetadata, PluginCli, PluginClient, PluginError, PluginErrorCode,
    PluginEvent, ProgressSink, PublishOk, PurchaseHintParams, PutResult, ReadResult,
    ResolvedStatement, RevokeAccountParams, SearchCatalogParams, SocketClosed,
    SocketConnectRequest, SocketFrame, SocketFrameMatch, SocketHandler, SocketHeartbeat,
    SocketInfo, SocketMessage, Sockets, Source, StatementResult, TypedDbStatement, WebhookHandler,
    WebhookHeader, WebhookRequest, WriteOptions, MAX_EVENT_PAYLOAD_BYTES, MAX_SCALAR_BYTES,
    PRODUCT_API_VERSION,
};
use bookclerk_workerd::pin::binary_name;
use tokio::io::AsyncReadExt;
use tokio::process::Command;

fn rebuild_test_path(path: &Path) -> PathBuf {
    let s = path.to_string_lossy().into_owned();
    assert!(!s.contains("..") && !s.contains('\0'));
    PathBuf::from(s)
}

fn create_dir_test(path: &Path) {
    let path = rebuild_test_path(path);
    std::fs::create_dir_all(&path).expect("mkdir");
}

fn find_workerd() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("BOOKCLERK_WORKERD_BIN") {
        if let Ok(path) = bookclerk_sandbox::require_spawn_executable(Path::new(&p)) {
            return Some(path);
        }
    }
    let launcher = PathBuf::from(env!("CARGO_BIN_EXE_bookclerk-workerd"));
    launcher
        .parent()
        .and_then(|dir| bookclerk_sandbox::require_spawn_executable(&dir.join(binary_name())).ok())
}

fn find_echo_guest() -> Option<PathBuf> {
    let launcher = PathBuf::from(env!("CARGO_BIN_EXE_bookclerk-workerd"));
    let dir = launcher.parent()?;
    let candidate = dir.join(format!(
        "bookclerk-plugin-echo-native-rust{}",
        std::env::consts::EXE_SUFFIX
    ));
    bookclerk_sandbox::require_spawn_executable(&candidate).ok()
}

fn find_local_guest() -> Option<PathBuf> {
    let launcher = PathBuf::from(env!("CARGO_BIN_EXE_bookclerk-workerd"));
    let dir = launcher.parent()?;
    let candidate = dir.join(format!(
        "bookclerk-plugin-destination-local{}",
        std::env::consts::EXE_SUFFIX
    ));
    bookclerk_sandbox::require_spawn_executable(&candidate).ok()
}

/// Opens the guest's `storage` entrypoint for one operator-wide invocation.
async fn open_storage(client: &PluginClient, id: &str) -> DestinationClient {
    client
        .open(
            &Invocation {
                id: id.into(),
                ..Default::default()
            },
            HostBindings::default(),
        )
        .await
        .expect("open")
        .storage
        .expect("guest exports `storage`")
}

/// Opens the guest's event consumer for one operator-wide invocation.
async fn open_event_consumer(client: &PluginClient) -> EventConsumerClient {
    client
        .open(
            &Invocation {
                id: "events".into(),
                ..Default::default()
            },
            HostBindings::default(),
        )
        .await
        .expect("open")
        .event_consumer
        .expect("guest exports an event consumer")
}

/// Delivers one event and returns its single result.
async fn deliver(
    consumer: &EventConsumerClient,
    event: DomainEvent,
) -> bookclerk_plugin_abi::Result<EventResult> {
    let mut results = consumer.event(vec![event]).await?;
    assert_eq!(results.len(), 1, "one result per delivered event");
    Ok(results.pop().expect("one result"))
}

async fn destination_roundtrip(client: &PluginClient) {
    let dest = open_storage(client, "roundtrip").await;
    dest.put(
        "conformance/hello",
        Box::pin(std::io::Cursor::new(b"abc".to_vec())),
        WriteOptions::default(),
    )
    .await
    .expect("put");
    let got = dest.get("conformance/hello", None).await.expect("get");
    let mut buf = Vec::new();
    let mut body = got.body;
    body.read_to_end(&mut buf).await.unwrap();
    assert_eq!(buf, b"abc");
    let head = dest.head("conformance/hello").await.expect("head");
    assert!(head.is_some(), "head after put");
    drop(dest);
    let dest = open_storage(client, "after-dispose").await;
    let got = dest
        .get("conformance/hello", None)
        .await
        .expect("get after dispose");
    let mut buf2 = Vec::new();
    let mut body2 = got.body;
    body2.read_to_end(&mut buf2).await.unwrap();
    assert_eq!(buf2, b"abc", "bytes survive capability dispose");
}

async fn destination_ranges(client: &PluginClient) {
    let dest = open_storage(client, "ranges").await;
    dest.put(
        "r/empty",
        Box::pin(std::io::Cursor::new(Vec::<u8>::new())),
        WriteOptions::default(),
    )
    .await
    .expect("empty put");
    let payload = b"abcdefghijklmnopqrstuvwxyz".to_vec();
    dest.put(
        "r/alpha",
        Box::pin(std::io::Cursor::new(payload.clone())),
        WriteOptions {
            content_length: Some(payload.len() as u64),
            ..WriteOptions::default()
        },
    )
    .await
    .expect("alpha put");
    let head = dest.head("r/alpha").await.expect("head").expect("found");
    assert_eq!(head.size, payload.len() as u64);
    let exact = dest
        .get(
            "r/alpha",
            Some(ByteRange {
                offset: 2,
                length: Some(3),
            }),
        )
        .await
        .expect("exact range");
    assert_eq!(
        exact.meta.size,
        payload.len() as u64,
        "size is the whole object"
    );
    let mut body = exact.body;
    let mut buf = Vec::new();
    body.read_to_end(&mut buf).await.unwrap();
    assert_eq!(buf, b"cde");
    let tail = dest
        .get(
            "r/alpha",
            Some(ByteRange {
                offset: 24,
                length: None,
            }),
        )
        .await
        .expect("to end");
    let mut body = tail.body;
    buf.clear();
    body.read_to_end(&mut buf).await.unwrap();
    assert_eq!(buf, b"yz");
    let past = dest
        .get(
            "r/alpha",
            Some(ByteRange {
                offset: 100,
                length: None,
            }),
        )
        .await;
    let err = match past {
        Ok(_) => panic!("range past end must fail"),
        Err(err) => err,
    };
    assert!(
        err.message.contains("past") || err.message.contains("range"),
        "{}",
        err.message
    );
    let empty = dest.get("r/empty", None).await.expect("empty get");
    assert_eq!(empty.meta.size, 0);
    let mut body = empty.body;
    buf.clear();
    body.read_to_end(&mut buf).await.unwrap();
    assert!(buf.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn workerd_author_conformance_vectors() {
    let Some(workerd) = find_workerd() else {
        panic!(
            "pinned workerd binary missing; run `cargo ensure-workerd`. Do not set BOOKCLERK_SKIP_WORKERD."
        );
    };
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/stream");
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let mut child = Command::new(env!("CARGO_BIN_EXE_bookclerk-workerd"))
                .env("BOOKCLERK_PLUGIN_ROOT", &fixture)
                .env("BOOKCLERK_WORKERD_BIN", &workerd)
                .env("TMPDIR", tmp.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .kill_on_drop(true)
                .spawn()
                .expect("spawn bookclerk-workerd");
            let stdin = child.stdin.take().expect("stdin");
            let stdout = child.stdout.take().expect("stdout");
            let (client, rpc) = connect_plugin(stdout, stdin, 64 * 1024);
            tokio::task::spawn_local(rpc);
            let desc = tokio::time::timeout(Duration::from_secs(90), client.describe())
                .await
                .expect("describe timed out")
                .expect("describe");
            assert_eq!(desc.api_version, PRODUCT_API_VERSION);
            destination_roundtrip(&client).await;
            let _ = child.kill().await;
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn direct_capnp_local_conformance_vectors() {
    let Some(guest) = find_local_guest() else {
        panic!(
            "bookclerk-plugin-destination-local missing beside bookclerk-workerd; \
             run `cargo build -p bookclerk-plugin-destination-local -p bookclerk-workerd`"
        );
    };
    let tmp = tempfile::tempdir().expect("tmpdir");
    let out = tmp.path().join("out");
    create_dir_test(&out);
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let mut child = Command::new(&guest)
                .env("BOOKCLERK_OUTPUT_LOCAL_ROOT", &out)
                .env("TMPDIR", tmp.path())
                .env("HOME", tmp.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .kill_on_drop(true)
                .spawn()
                .expect("spawn local guest");
            let stdin = child.stdin.take().expect("stdin");
            let stdout = child.stdout.take().expect("stdout");
            let (client, rpc) = connect_plugin(stdout, stdin, 64 * 1024);
            tokio::task::spawn_local(rpc);
            let desc = tokio::time::timeout(Duration::from_secs(30), client.describe())
                .await
                .expect("describe timed out")
                .expect("describe");
            assert_eq!(desc.api_version, PRODUCT_API_VERSION);
            assert_eq!(desc.id, "local");
            destination_roundtrip(&client).await;
            destination_ranges(&client).await;
            let _ = child.kill().await;
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn native_behind_workerd_local_conformance_vectors() {
    let Some(workerd) = find_workerd() else {
        panic!(
            "pinned workerd binary missing; run `cargo ensure-workerd`. Do not set BOOKCLERK_SKIP_WORKERD."
        );
    };
    let Some(guest) = find_local_guest() else {
        panic!(
            "bookclerk-plugin-destination-local missing; run `cargo build -p bookclerk-plugin-destination-local`"
        );
    };
    let tmp = tempfile::tempdir().expect("tmpdir");
    let root = tmp.path().join("plugin");
    create_dir_test(&root);
    std::fs::write(
        root.join("plugin.toml"),
        r#"api_version = 3
id = "local"
runtime = "native"
command = "./bookclerk-plugin-destination-local"
entrypoints = ["storage"]

[capabilities.network]
mode = "deny"
"#,
    )
    .expect("plugin.toml");
    let out = tmp.path().join("out");
    create_dir_test(&out);
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let mut child = spawn_native_behind_workerd(
                &workerd,
                &root,
                &guest,
                tmp.path(),
                &[("BOOKCLERK_OUTPUT_LOCAL_ROOT", out.as_path())],
            );
            let stdin = child.gateway.stdin.take().expect("stdin");
            let stdout = child.gateway.stdout.take().expect("stdout");
            let (client, rpc) = connect_plugin(stdout, stdin, 64 * 1024);
            tokio::task::spawn_local(rpc);
            let desc = tokio::time::timeout(Duration::from_secs(90), client.describe())
                .await
                .expect("describe timed out — native-behind-workerd failed to start")
                .expect("describe");
            assert_eq!(desc.api_version, PRODUCT_API_VERSION);
            assert_eq!(desc.id, "local");
            destination_roundtrip(&client).await;
            destination_ranges(&client).await;
            let _ = child.gateway.kill().await;
        })
        .await;
}

fn sample_event(event_type: &str) -> DomainEvent {
    DomainEvent {
        event_id: "e1".into(),
        event_type: event_type.into(),
        schema_version: 1,
        occurred_at_unix_ms: 1,
        deduplication_key: "k".into(),
        delivery_attempt: 1,
        payload: b"{}".to_vec(),
        ..DomainEvent::default()
    }
}

async fn event_result_vectors(client: &PluginClient) {
    let consumer = open_event_consumer(client).await;
    assert_eq!(
        deliver(&consumer, sample_event("book_acquired"))
            .await
            .expect("ack"),
        EventResult::Ack
    );
    assert_eq!(
        deliver(&consumer, sample_event("test_retry"))
            .await
            .expect("retry"),
        EventResult::Retry {
            retry_at_unix_ms: 1,
            reason: "echo retry".into(),
        }
    );
    assert_eq!(
        deliver(&consumer, sample_event("test_reject"))
            .await
            .expect("reject"),
        EventResult::Reject {
            reason: "echo reject".into(),
        }
    );
    assert_eq!(
        deliver(&consumer, sample_event("test_dead_letter"))
            .await
            .expect("deadLetter"),
        EventResult::DeadLetter {
            reason: "echo dead letter".into(),
        }
    );
    assert_eq!(
        deliver(&consumer, sample_event("test_suspend"))
            .await
            .expect("suspend"),
        EventResult::Suspended {
            checkpoint_json: r#"{"n":1}"#.into(),
            checkpoint_schema_version: 1,
            wake_at_unix_ms: 1,
            wake_on_event_type: String::new(),
            wake_on_filter_json: String::new(),
        }
    );
    let mut oversized = sample_event("book_acquired");
    oversized.payload = vec![0; MAX_EVENT_PAYLOAD_BYTES as usize + 1];
    let err = deliver(&consumer, oversized)
        .await
        .expect_err("oversized payload");
    assert_eq!(
        err.code,
        bookclerk_plugin_abi::PluginErrorCode::PayloadTooLarge
    );
}

/// Host-side `EVENTS` publisher for the contract: records what the guest
/// published and fails closed on anything but the one granted producer.
#[derive(Default)]
struct RecordingPublisher {
    /// Events the guest published, in order.
    published: Mutex<Vec<PluginEvent>>,
    /// Read requests the guest sent, in order.
    reads: Mutex<Vec<EventReadRequest>>,
}

#[async_trait::async_trait(?Send)]
impl EventPublisher for RecordingPublisher {
    async fn publish(&self, event: PluginEvent) -> bookclerk_plugin_abi::Result<PublishOk> {
        if event.event_type != "fixture_pinged" {
            return Err(PluginError::forbidden(format!(
                "`{}` is not a granted producer",
                event.event_type
            )));
        }
        let mut published = self.published.lock().expect("recorder lock");
        let n = published.len();
        published.push(event);
        Ok(PublishOk {
            event_id: format!("evt-{n}"),
            duplicate: n > 0,
        })
    }

    async fn read(&self, request: EventReadRequest) -> bookclerk_plugin_abi::Result<EventReadPage> {
        if request.types.iter().any(|t| t != "fixture_pinged") {
            return Err(PluginError::forbidden("not a granted consumer"));
        }
        self.reads.lock().expect("recorder lock").push(request);
        Ok(EventReadPage {
            events: vec![DomainEvent {
                event_id: "evt-past".into(),
                event_type: "fixture_pinged".into(),
                schema_version: 1,
                deduplication_key: "evt-past".into(),
                payload: br#"{"n":1}"#.to_vec(),
                ..DomainEvent::default()
            }],
            cursor: "v1.next".into(),
            more: true,
            expired_event_ids: vec!["evt-past".into()],
            truncated: false,
        })
    }
}

/// `EVENTS` reaches the author only through the adapter's granted channel:
/// the publish lands on the host publisher with the guest's fields intact,
/// ungranted types fail closed, and an `open` without `Bindings.events`
/// leaves the author without the binding.
async fn events_binding_vectors(client: &PluginClient) {
    let recorder = Arc::new(RecordingPublisher::default());
    let publisher: Arc<dyn EventPublisher> = Arc::clone(&recorder) as Arc<dyn EventPublisher>;
    let opened = client
        .open(
            &Invocation {
                id: "events-granted".into(),
                account_id: "acct".into(),
                correlation_id: "corr-1".into(),
                ..Default::default()
            },
            HostBindings {
                events: Some(publisher),
                values: BindingValues {
                    scopes: vec![
                        "library.downloads:read".into(),
                        "plugins.price_dropped:read".into(),
                    ],
                    ..BindingValues::default()
                },
                ..HostBindings::default()
            },
        )
        .await
        .expect("open with EVENTS");
    let consumer = opened.event_consumer.expect("event consumer");
    let mut trigger = sample_event("test_publish");
    trigger.event_id = "trigger-1".into();
    trigger.payload = br#"{"n":7}"#.to_vec();
    trigger.correlation_id = "corr-from-event".into();
    let result = deliver(&consumer, trigger).await.expect("deliver");
    let EventResult::Reject { reason } = result else {
        panic!("fixture reports the publish outcome as a reject reason: {result:?}");
    };
    let ok: PublishOk = serde_json::from_str(&reason).unwrap_or_else(|err| {
        panic!("publish outcome must be a PublishOk JSON, got `{reason}`: {err}")
    });
    assert_eq!(ok.event_id, "evt-0");
    assert!(!ok.duplicate);
    {
        let published = recorder.published.lock().expect("recorder lock");
        assert_eq!(published.len(), 1, "one publish reached the host");
        let event = &published[0];
        assert_eq!(event.event_type, "fixture_pinged");
        assert_eq!(event.deduplication_key, "pinged:trigger-1");
        assert_eq!(event.correlation_id, "corr-from-event");
        assert_eq!(event.schema_version, 1);
        let payload: serde_json::Value = serde_json::from_slice(&event.payload).expect("json");
        assert_eq!(payload, serde_json::json!({ "from": "trigger-1", "n": 7 }));
    }
    let again = deliver(&consumer, sample_event("test_publish"))
        .await
        .expect("deliver");
    let EventResult::Reject { reason } = again else {
        panic!("unexpected {again:?}");
    };
    let ok: PublishOk = serde_json::from_str(&reason).expect("PublishOk");
    assert!(ok.duplicate, "host duplicate flag reaches the author");

    let mut asked = sample_event("test_granted");
    asked.payload = serde_json::json!({ "scopes": [
        "library.downloads:read",
        "library.downloads.identity:read",
        "plugins.price_dropped@platform:bookclerk/source-chirp:read",
    ] })
    .to_string()
    .into_bytes();
    assert_eq!(
        deliver(&consumer, asked).await.expect("deliver"),
        EventResult::Reject {
            reason: "[true,false,true]".into(),
        },
        "the author learns which scopes were approved"
    );

    let forbidden = deliver(&consumer, sample_event("test_publish_forbidden"))
        .await
        .expect("deliver");
    assert_eq!(
        forbidden,
        EventResult::Reject {
            reason: "publish failed: forbidden".into(),
        },
        "ungranted producer fails closed with the host's wire code"
    );
    assert_eq!(recorder.published.lock().expect("recorder lock").len(), 2);

    let read = deliver(&consumer, sample_event("test_read"))
        .await
        .expect("deliver");
    let EventResult::Reject { reason } = read else {
        panic!("unexpected {read:?}");
    };
    let page: serde_json::Value = serde_json::from_str(&reason)
        .unwrap_or_else(|err| panic!("read outcome must be JSON, got `{reason}`: {err}"));
    assert_eq!(
        page,
        serde_json::json!({
            "events": [{ "id": "evt-past", "attempt": 0, "payload": r#"{"n":1}"# }],
            "cursor": "v1.next",
            "more": true,
            "expiredEventIds": ["evt-past"],
            "truncated": false,
        }),
        "the host page reaches the author with bytes decoded"
    );
    let since = deliver(&consumer, sample_event("test_read_since"))
        .await
        .expect("deliver");
    assert_eq!(
        since,
        EventResult::Reject {
            reason: "read ok: 1".into(),
        }
    );
    {
        let reads = recorder.reads.lock().expect("recorder lock");
        assert_eq!(
            *reads,
            vec![
                EventReadRequest {
                    after: "v1.start".into(),
                    since_unix_ms: 0,
                    types: vec!["fixture_pinged".into()],
                    limit: 2,
                },
                EventReadRequest {
                    since_unix_ms: 5000,
                    ..EventReadRequest::default()
                },
            ],
            "the author's read options reach the host unchanged"
        );
    }
    let forbidden = deliver(&consumer, sample_event("test_read_forbidden"))
        .await
        .expect("deliver");
    assert_eq!(
        forbidden,
        EventResult::Reject {
            reason: "read failed: forbidden".into(),
        },
        "an ungranted consumer type fails closed with the host's wire code"
    );

    let plain = open_event_consumer(client).await;
    assert_eq!(
        deliver(&plain, sample_event("test_publish"))
            .await
            .expect("deliver"),
        EventResult::Reject {
            reason: "no EVENTS binding".into(),
        },
        "no Bindings.events → no EVENTS on the author env"
    );
}

/// Host-side named `[[databases]]` binding for the contract: echoes the
/// first bound parameter of every statement as one `int64` row and records
/// what it was asked to run.
#[derive(Default)]
struct EchoDatabase {
    requests: Mutex<Vec<ExecuteRequest>>,
}

#[async_trait::async_trait(?Send)]
impl GuestDatabase for EchoDatabase {
    async fn execute(&self, request: ExecuteRequest) -> bookclerk_plugin_abi::Result<ExecuteReply> {
        let statements = request
            .statements
            .iter()
            .map(|stmt| StatementResult {
                rows: vec![DbRow {
                    values: vec![stmt
                        .parameters
                        .first()
                        .cloned()
                        .unwrap_or(DbValue::Int64(0))],
                }],
                columns: vec![DbColumn {
                    name: "n".into(),
                    db_type: DbType::Int64,
                }],
                rows_affected: 0,
            })
            .collect();
        let operation_id = request.operation_id.clone();
        self.requests.lock().expect("requests").push(request);
        Ok(ExecuteReply {
            operation_id,
            statements,
            timing: DbTiming::default(),
        })
    }
}

/// A named `[[databases]]` binding granted at `open` reaches the author as
/// `env.DB` on every call of that `open`; the SQL and bound parameters cross
/// the granted `/db/execute` channel typed, and an `open` without the
/// binding leaves the author without it.
async fn databases_binding_vectors(client: &PluginClient) {
    let echo = Arc::new(EchoDatabase::default());
    let opened = client
        .open(
            &Invocation {
                id: "db-granted".into(),
                ..Default::default()
            },
            HostBindings {
                databases: vec![("DB".into(), Arc::clone(&echo) as Arc<dyn GuestDatabase>)],
                ..HostBindings::default()
            },
        )
        .await
        .expect("open with DB");
    let consumer = opened.event_consumer.expect("event consumer");
    let result = deliver(&consumer, sample_event("test_database"))
        .await
        .expect("deliver");
    let EventResult::Reject { reason } = result else {
        panic!("fixture reports the first row as a reject reason: {result:?}");
    };
    let row: serde_json::Value = serde_json::from_str(&reason)
        .unwrap_or_else(|err| panic!("first row must be JSON, got `{reason}`: {err}"));
    assert_eq!(row["n"]["value"], serde_json::json!(41), "row: {row}");
    {
        let requests = echo.requests.lock().expect("requests");
        assert_eq!(
            requests.len(),
            1,
            "one typed batch reached the host binding"
        );
        assert_eq!(requests[0].statements.len(), 1);
        assert_eq!(requests[0].statements[0].sql, "SELECT ? AS n");
        assert_eq!(
            requests[0].statements[0].parameters,
            vec![DbValue::Int64(41)]
        );
    }

    let plain = open_event_consumer(client).await;
    assert_eq!(
        deliver(&plain, sample_event("test_database"))
            .await
            .expect("deliver"),
        EventResult::Reject {
            reason: "no DB binding".into(),
        },
        "no Bindings.databases → no env.DB on the author"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn workerd_author_event_vectors() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/events");
    run_events_fixture(&fixture, true).await;
}

/// Binding errors keep their wire codes for an author on a compatibility
/// date before Workers RPC's enhanced error serialization: the adapter
/// settles failures into values instead of throwing them across the hop.
#[tokio::test(flavor = "current_thread")]
async fn workerd_author_binding_errors_keep_codes_on_an_old_compatibility_date() {
    let copy = old_compatibility_date_copy("events");
    run_events_fixture(copy.path(), false).await;
}

/// Author errors keep their wire codes on a compatibility date before
/// Workers RPC's enhanced error serialization: every dispatch method goes
/// through the author's `bookclerkSettle`, so a thrown `PluginError` crosses
/// the adapter → author hop as a value.
#[tokio::test(flavor = "current_thread")]
async fn workerd_author_storefront_vectors_on_an_old_compatibility_date() {
    let workerd = require_workerd();
    let copy = old_compatibility_date_copy("storefront");
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (mut child, client) =
                spawn_author(&workerd, copy.path(), tmp.path(), "storefront_fixture").await;
            storefront_vectors(&client, false).await;
            let _ = child.kill().await;
        })
        .await;
}

/// Copies a workerd fixture with its compatibility date moved back to
/// 2025-01-01, before Workers RPC kept an error's own properties.
///
/// # Arguments
///
/// * `name` - Fixture directory under `tests/fixtures`.
///
/// # Returns
///
/// The temporary plugin root holding `plugin.toml` and `modules/`.
fn old_compatibility_date_copy(name: &str) -> tempfile::TempDir {
    fixture_copy(name, |manifest| {
        manifest.replace(
            "compatibility_date = \"2026-08-01\"",
            "compatibility_date = \"2025-01-01\"",
        )
    })
}

/// Copies a workerd fixture with its `plugin.toml` changed by `edit`.
///
/// # Arguments
///
/// * `name` - Fixture directory under `tests/fixtures`.
/// * `edit` - Returns the changed manifest text.
///
/// # Returns
///
/// The temporary plugin root holding `plugin.toml` and `modules/`.
fn fixture_copy(name: &str, edit: impl FnOnce(&str) -> String) -> tempfile::TempDir {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let copy = tempfile::tempdir().expect("fixture copy");
    let manifest = std::fs::read_to_string(source.join("plugin.toml")).expect("plugin.toml");
    let edited = edit(&manifest);
    assert_ne!(edited, manifest, "the fixture holds what this test changes");
    std::fs::write(copy.path().join("plugin.toml"), edited).expect("write plugin.toml");
    let modules = copy.path().join("modules");
    std::fs::create_dir(&modules).expect("modules dir");
    for entry in std::fs::read_dir(source.join("modules")).expect("fixture modules") {
        let entry = entry.expect("module entry");
        std::fs::copy(entry.path(), modules.join(entry.file_name())).expect("copy module");
    }
    copy
}

/// A guest answers a webhook request with its own `Response`: status, type
/// and body arrive, and a failure or a disallowed status is an error.
async fn webhook_answer_vectors(client: &PluginClient) {
    let handler = client
        .open(
            &Invocation {
                id: "webhook".into(),
                ..Default::default()
            },
            HostBindings::default(),
        )
        .await
        .expect("open")
        .webhook_handler
        .expect("guest exports a webhook handler");
    let request = |body: &str| WebhookRequest {
        name: "commands".into(),
        received_at_unix_ms: 1_000,
        deadline_unix_ms: 3_500,
        headers: vec![WebhookHeader {
            name: "x-id".into(),
            value: "7".into(),
        }],
        body: body.as_bytes().to_vec(),
    };
    let answer = handler.respond(request("hello")).await.expect("answered");
    assert_eq!(answer.status, 202);
    assert_eq!(answer.content_type.as_deref(), Some("application/json"));
    let body: serde_json::Value = serde_json::from_slice(&answer.body).expect("JSON body");
    assert_eq!(
        body,
        serde_json::json!({ "name": "commands", "id": "7", "echo": "hello" })
    );
    for bad in ["fail", "redirect"] {
        handler
            .respond(request(bad))
            .await
            .expect_err("a failed handler and a redirect are refused");
    }
}

/// Spawns the events fixture at `fixture` behind `bookclerk-workerd` and
/// runs the event vectors against it.
///
/// # Arguments
///
/// * `fixture` - Plugin root holding `plugin.toml` and `modules/`.
/// * `all` - Run every vector set; `false` runs only the `EVENTS` binding
///   vectors.
async fn run_events_fixture(fixture: &Path, all: bool) {
    let Some(workerd) = find_workerd() else {
        panic!(
            "pinned workerd binary missing; run `cargo ensure-workerd`. Do not set BOOKCLERK_SKIP_WORKERD."
        );
    };
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let mut child = Command::new(env!("CARGO_BIN_EXE_bookclerk-workerd"))
                .env("BOOKCLERK_PLUGIN_ROOT", fixture)
                .env("BOOKCLERK_WORKERD_BIN", &workerd)
                .env("TMPDIR", tmp.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .kill_on_drop(true)
                .spawn()
                .expect("spawn bookclerk-workerd events fixture");
            let stdin = child.stdin.take().expect("stdin");
            let stdout = child.stdout.take().expect("stdout");
            let (client, rpc) = connect_plugin(stdout, stdin, 64 * 1024);
            tokio::task::spawn_local(rpc);
            let desc = tokio::time::timeout(Duration::from_secs(90), client.describe())
                .await
                .expect("describe timed out")
                .expect("describe");
            assert_eq!(desc.api_version, PRODUCT_API_VERSION);
            assert_eq!(desc.id, "events_fixture");
            if all {
                event_result_vectors(&client).await;
            }
            events_binding_vectors(&client).await;
            webhook_answer_vectors(&client).await;
            if all {
                databases_binding_vectors(&client).await;
            }
            let _ = child.kill().await;
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn direct_capnp_echo_event_vectors() {
    let Some(guest) = find_echo_guest() else {
        panic!(
            "bookclerk-plugin-echo-native-rust missing beside bookclerk-workerd; \
             run `cargo build -p bookclerk-plugin-echo-native-rust -p bookclerk-workerd`"
        );
    };
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let mut child = Command::new(&guest)
                .env("TMPDIR", tmp.path())
                .env("HOME", tmp.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .kill_on_drop(true)
                .spawn()
                .expect("spawn echo native rust");
            let stdin = child.stdin.take().expect("stdin");
            let stdout = child.stdout.take().expect("stdout");
            let (client, rpc) = connect_plugin(stdout, stdin, 64 * 1024);
            tokio::task::spawn_local(rpc);
            let desc = tokio::time::timeout(Duration::from_secs(30), client.describe())
                .await
                .expect("describe timed out")
                .expect("describe");
            assert_eq!(desc.api_version, PRODUCT_API_VERSION);
            assert_eq!(desc.id, "echo_native_rust");
            event_result_vectors(&client).await;
            let _ = child.kill().await;
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn native_behind_workerd_echo_event_vectors() {
    let Some(workerd) = find_workerd() else {
        panic!(
            "pinned workerd binary missing; run `cargo ensure-workerd`. Do not set BOOKCLERK_SKIP_WORKERD."
        );
    };
    let Some(guest) = find_echo_guest() else {
        panic!(
            "bookclerk-plugin-echo-native-rust missing; run `cargo build -p bookclerk-plugin-echo-native-rust`"
        );
    };
    let tmp = tempfile::tempdir().expect("tmpdir");
    let root = tmp.path().join("plugin");
    create_dir_test(&root);
    std::fs::write(
        root.join("plugin.toml"),
        r#"api_version = 3
id = "echo_native_rust"
runtime = "native"
command = "./bookclerk-plugin-echo-native-rust"

[capabilities.network]
mode = "deny"

[[events.consumers]]
type = "book_acquired"
schema_versions = [1]
supports_suspend = true
"#,
    )
    .expect("plugin.toml");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let mut child = spawn_native_behind_workerd(&workerd, &root, &guest, tmp.path(), &[]);
            let stdin = child.gateway.stdin.take().expect("stdin");
            let stdout = child.gateway.stdout.take().expect("stdout");
            let (client, rpc) = connect_plugin(stdout, stdin, 64 * 1024);
            tokio::task::spawn_local(rpc);
            let desc = tokio::time::timeout(Duration::from_secs(90), client.describe())
                .await
                .expect("describe timed out — native-behind-workerd echo failed to start")
                .expect("describe");
            assert_eq!(desc.api_version, PRODUCT_API_VERSION);
            event_result_vectors(&client).await;
            let _ = child.gateway.kill().await;
        })
        .await;
}

fn find_sqlite_guest() -> Option<PathBuf> {
    let launcher = PathBuf::from(env!("CARGO_BIN_EXE_bookclerk-workerd"));
    let dir = launcher.parent()?;
    let candidate = dir.join(format!(
        "bookclerk-plugin-database-sqlite{}",
        std::env::consts::EXE_SUFFIX
    ));
    bookclerk_sandbox::require_spawn_executable(&candidate).ok()
}

/// Gateway + sibling guest joined by inherited RPC/proxy links.
struct NativeBehind {
    gateway: GatewayProc,
    #[cfg(unix)]
    _guest: tokio::process::Child,
    #[cfg(windows)]
    _guest: Option<bookclerk_sandbox::spawn::HandleListChild>,
}

impl NativeBehind {
    async fn kill(&mut self) {
        let _ = self.gateway.kill().await;
        #[cfg(unix)]
        {
            let _ = self._guest.kill().await;
        }
        #[cfg(windows)]
        {
            self._guest.take();
        }
    }
}

#[cfg(unix)]
type GatewayProc = tokio::process::Child;

#[cfg(windows)]
struct GatewayProc {
    _proc: Option<bookclerk_sandbox::spawn::HandleListChild>,
    stdin: Option<PipeWriter>,
    stdout: Option<PipeReader>,
}

#[cfg(windows)]
impl GatewayProc {
    async fn kill(&mut self) -> std::io::Result<()> {
        self._proc.take();
        Ok(())
    }
}

/// Spawns `bookclerk-workerd` as a link-driven gateway and `guest` as its sibling.
///
/// Extra environment is applied to the native guest (sqlite path, local output).
fn spawn_native_behind_workerd(
    workerd: &Path,
    root: &Path,
    guest: &Path,
    tmp: &Path,
    extra_env: &[(&str, &Path)],
) -> NativeBehind {
    let session = tmp.join(format!(
        "session-{:x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    create_dir_test(&session);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&session, std::fs::Permissions::from_mode(0o700))
            .expect("chmod session");
    }

    #[cfg(unix)]
    let (gateway, guest_child) = {
        use bookclerk_sandbox::DuplexLink;
        let (proxy_gw, proxy_guest) = DuplexLink::pair().expect("proxy link");
        let (rpc_gw, rpc_guest) = DuplexLink::pair().expect("rpc link");
        let guest_child = spawn_sibling_guest(guest, rpc_guest, &proxy_guest, tmp, extra_env);
        let gateway = spawn_sibling_gateway(workerd, root, &session, &rpc_gw, &proxy_gw);
        drop(rpc_gw);
        drop(proxy_gw);
        drop(proxy_guest);
        (gateway, guest_child)
    };
    #[cfg(windows)]
    let (gateway, guest_child) = {
        use bookclerk_sandbox::StdioEnds;
        let StdioEnds {
            host_stdin: rpc_write,
            host_stdout: rpc_read,
            guest_stdin,
            guest_stdout,
        } = StdioEnds::pair().expect("rpc pipes");
        let StdioEnds {
            host_stdin: proxy_write,
            host_stdout: proxy_read,
            guest_stdin: proxy_guest_read,
            guest_stdout: proxy_guest_write,
        } = StdioEnds::pair_overlapped().expect("proxy pipes");
        let guest_child = spawn_sibling_guest(
            guest,
            guest_stdin,
            guest_stdout,
            proxy_guest_read,
            proxy_guest_write,
            tmp,
            extra_env,
        );
        let gateway = spawn_sibling_gateway(
            workerd,
            root,
            &session,
            &rpc_read,
            &rpc_write,
            &proxy_read,
            &proxy_write,
        );
        drop((rpc_read, rpc_write, proxy_read, proxy_write));
        (gateway, guest_child)
    };
    NativeBehind {
        gateway,
        #[cfg(unix)]
        _guest: guest_child,
        #[cfg(windows)]
        _guest: Some(guest_child),
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn spawn_sibling_guest(
    guest: &Path,
    rpc: bookclerk_sandbox::DuplexLink,
    proxy: &bookclerk_sandbox::DuplexLink,
    tmp: &Path,
    extra_env: &[(&str, &Path)],
) -> tokio::process::Child {
    use bookclerk_sandbox::{inherit_fd_at, GUEST_PROXY_FD, SOCKET_PROXY_ENV};

    let stdin = rpc.try_clone().expect("dup rpc for stdin");
    let proxy_src = proxy.as_raw_fd();
    let mut cmd = Command::new(guest);
    cmd.stdin(Stdio::from(stdin.into_owned_fd()))
        .stdout(Stdio::from(rpc.into_owned_fd()))
        .stderr(Stdio::inherit())
        .env("TMPDIR", tmp)
        .env("HOME", tmp)
        .env(SOCKET_PROXY_ENV, format!("fd:{GUEST_PROXY_FD}"))
        .kill_on_drop(true);
    for (key, value) in extra_env {
        cmd.env(key, value);
    }
    unsafe {
        cmd.pre_exec(move || inherit_fd_at(proxy_src, GUEST_PROXY_FD));
    }
    cmd.spawn().expect("spawn sibling guest")
}

#[cfg(windows)]
fn spawn_sibling_guest(
    guest: &Path,
    rpc_stdin: bookclerk_sandbox::DuplexHalf,
    rpc_stdout: bookclerk_sandbox::DuplexHalf,
    proxy_read: bookclerk_sandbox::DuplexHalf,
    proxy_write: bookclerk_sandbox::DuplexHalf,
    tmp: &Path,
    extra_env: &[(&str, &Path)],
) -> bookclerk_sandbox::spawn::HandleListChild {
    use bookclerk_sandbox::{SOCKET_PROXY_ENV, SOCKET_PROXY_WRITE_ENV};

    let proxy_read_dup = duplicate_half(&proxy_read);
    let proxy_write_dup = duplicate_half(&proxy_write);
    let proxy_read_value = raw_value(&proxy_read_dup);
    let proxy_write_value = raw_value(&proxy_write_dup);
    drop(proxy_read);
    drop(proxy_write);
    let mut env = process_env();
    upsert_env(&mut env, "TMP", tmp.as_os_str());
    upsert_env(&mut env, "TEMP", tmp.as_os_str());
    upsert_env(&mut env, "HOME", tmp.as_os_str());
    upsert_env(
        &mut env,
        SOCKET_PROXY_ENV,
        std::ffi::OsStr::new(&format!("handle:{proxy_read_value}")),
    );
    upsert_env(
        &mut env,
        SOCKET_PROXY_WRITE_ENV,
        std::ffi::OsStr::new(&format!("handle:{proxy_write_value}")),
    );
    for (key, value) in extra_env {
        upsert_env(&mut env, key, value.as_os_str());
    }
    let stdin = rpc_stdin.into_owned_handle();
    let stdout = rpc_stdout.into_owned_handle();
    let mut child = bookclerk_sandbox::spawn::spawn_with_handle_list(
        guest,
        tmp,
        env,
        Some(stdin),
        Some(stdout),
        vec![proxy_read_dup, proxy_write_dup],
    )
    .expect("spawn sibling guest");
    drain_stderr(child.take_stderr());
    child
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn spawn_sibling_gateway(
    workerd: &Path,
    root: &Path,
    session: &Path,
    rpc: &bookclerk_sandbox::DuplexLink,
    proxy: &bookclerk_sandbox::DuplexLink,
) -> tokio::process::Child {
    use bookclerk_sandbox::{
        GATEWAY_GUEST_RPC_ENV, GATEWAY_PROXY_ENV, GATEWAY_PROXY_FD, GATEWAY_RPC_FD,
        WORKERD_STATE_DIR_ENV,
    };

    let rpc_src = rpc.as_raw_fd();
    let proxy_src = proxy.as_raw_fd();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_bookclerk-workerd"));
    cmd.env("BOOKCLERK_PLUGIN_ROOT", root)
        .env("BOOKCLERK_WORKERD_BIN", workerd)
        .env(GATEWAY_GUEST_RPC_ENV, format!("fd:{GATEWAY_RPC_FD}"))
        .env(GATEWAY_PROXY_ENV, format!("fd:{GATEWAY_PROXY_FD}"))
        .env(WORKERD_STATE_DIR_ENV, session)
        .env("TMPDIR", session)
        .env("HOME", session)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true);
    unsafe {
        cmd.pre_exec(move || {
            inherit_fds_at([(rpc_src, GATEWAY_RPC_FD), (proxy_src, GATEWAY_PROXY_FD)])
        });
    }
    cmd.spawn().expect("spawn native-behind-workerd gateway")
}

/// Install each `(src, dest)` pair in the child without one `dup2` clobbering
/// a later source.
///
/// Parallel tests in this binary close and reopen descriptors, so a link can
/// land on another pair's destination slot (the proxy end on fd 3 is enough).
/// Moving every source above the highest slot first keeps the installs
/// independent, like the host's own `inherit_mapped_fds`.
///
/// # Errors
///
/// Returns the OS error from `fcntl(F_DUPFD_CLOEXEC)` or `dup2`.
/// Call it only in the child after `fork` and before `exec`, with every `src`
/// open.
#[cfg(unix)]
#[allow(unsafe_code)]
fn inherit_fds_at<const N: usize>(
    pairs: [(std::os::fd::RawFd, std::os::fd::RawFd); N],
) -> std::io::Result<()> {
    let floor = pairs.iter().map(|&(_, dest)| dest).max().unwrap_or(2) + 1;
    let mut moved = pairs;
    for (src, _) in &mut moved {
        let copy = unsafe { libc::fcntl(*src, libc::F_DUPFD_CLOEXEC, floor) };
        if copy < 0 {
            return Err(std::io::Error::last_os_error());
        }
        *src = copy;
    }
    for (copy, dest) in moved {
        bookclerk_sandbox::inherit_fd_at(copy, dest)?;
    }
    Ok(())
}

#[cfg(windows)]
fn spawn_sibling_gateway(
    workerd: &Path,
    root: &Path,
    session: &Path,
    rpc_read: &bookclerk_sandbox::DuplexHalf,
    rpc_write: &bookclerk_sandbox::DuplexHalf,
    proxy_read: &bookclerk_sandbox::DuplexHalf,
    proxy_write: &bookclerk_sandbox::DuplexHalf,
) -> GatewayProc {
    use bookclerk_sandbox::{
        GATEWAY_GUEST_RPC_ENV, GATEWAY_GUEST_RPC_WRITE_ENV, GATEWAY_PROXY_ENV,
        GATEWAY_PROXY_WRITE_ENV, WORKERD_STATE_DIR_ENV,
    };

    let rpc_read_dup = duplicate_half(rpc_read);
    let rpc_write_dup = duplicate_half(rpc_write);
    let proxy_read_dup = duplicate_half(proxy_read);
    let proxy_write_dup = duplicate_half(proxy_write);
    let rpc_read_value = raw_value(&rpc_read_dup);
    let rpc_write_value = raw_value(&rpc_write_dup);
    let proxy_read_value = raw_value(&proxy_read_dup);
    let proxy_write_value = raw_value(&proxy_write_dup);
    let mut env = process_env();
    upsert_env(&mut env, "BOOKCLERK_PLUGIN_ROOT", root.as_os_str());
    upsert_env(&mut env, "BOOKCLERK_WORKERD_BIN", workerd.as_os_str());
    upsert_env(
        &mut env,
        GATEWAY_GUEST_RPC_ENV,
        std::ffi::OsStr::new(&format!("handle:{rpc_read_value}")),
    );
    upsert_env(
        &mut env,
        GATEWAY_GUEST_RPC_WRITE_ENV,
        std::ffi::OsStr::new(&format!("handle:{rpc_write_value}")),
    );
    upsert_env(
        &mut env,
        GATEWAY_PROXY_ENV,
        std::ffi::OsStr::new(&format!("handle:{proxy_read_value}")),
    );
    upsert_env(
        &mut env,
        GATEWAY_PROXY_WRITE_ENV,
        std::ffi::OsStr::new(&format!("handle:{proxy_write_value}")),
    );
    upsert_env(&mut env, WORKERD_STATE_DIR_ENV, session.as_os_str());
    upsert_env(&mut env, "TMP", session.as_os_str());
    upsert_env(&mut env, "TEMP", session.as_os_str());
    upsert_env(&mut env, "HOME", session.as_os_str());
    let mut child = bookclerk_sandbox::spawn::spawn_with_handle_list(
        Path::new(env!("CARGO_BIN_EXE_bookclerk-workerd")),
        session,
        env,
        None,
        None,
        vec![rpc_read_dup, rpc_write_dup, proxy_read_dup, proxy_write_dup],
    )
    .expect("spawn native-behind-workerd gateway");
    let stdin = child.take_stdin().map(spawn_writer);
    let stdout = child.take_stdout().map(spawn_reader);
    drain_stderr(child.take_stderr());
    GatewayProc {
        _proc: Some(child),
        stdin,
        stdout,
    }
}

#[cfg(windows)]
fn process_env() -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
    std::env::vars_os().collect()
}

#[cfg(windows)]
fn upsert_env(
    env: &mut Vec<(std::ffi::OsString, std::ffi::OsString)>,
    key: &str,
    value: &std::ffi::OsStr,
) {
    env.retain(|(existing, _)| existing != std::ffi::OsStr::new(key));
    env.push((key.into(), value.to_os_string()));
}

#[cfg(windows)]
fn duplicate_half(link: &bookclerk_sandbox::DuplexHalf) -> std::os::windows::io::OwnedHandle {
    bookclerk_sandbox::duplicate_owned_handle(link.as_raw_handle()).expect("duplicate sibling pipe")
}

#[cfg(windows)]
fn raw_value(handle: &std::os::windows::io::OwnedHandle) -> u64 {
    use std::os::windows::io::AsRawHandle;
    handle.as_raw_handle() as usize as u64
}

#[cfg(windows)]
fn drain_stderr(stderr: Option<std::fs::File>) {
    let Some(mut stderr) = stderr else {
        return;
    };
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut stderr, &mut std::io::stderr());
    });
}

/// Bytes read from a child pipe on a background thread.
#[cfg(windows)]
struct PipeReader {
    rx: std::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>,
    buf: Vec<u8>,
    pos: usize,
    waker: Arc<Mutex<Option<std::task::Waker>>>,
    eof: bool,
}

#[cfg(windows)]
fn spawn_reader(mut file: std::fs::File) -> PipeReader {
    let (tx, rx) = std::sync::mpsc::sync_channel(32);
    let waker = Arc::new(Mutex::new(None));
    let wake_slot = Arc::clone(&waker);
    std::thread::spawn(move || {
        let mut buf = [0_u8; 8192];
        loop {
            match std::io::Read::read(&mut file, &mut buf) {
                Ok(0) => {
                    let _ = tx.send(Ok(Vec::new()));
                    wake(&wake_slot);
                    break;
                }
                Ok(n) => {
                    if tx.send(Ok(buf[..n].to_vec())).is_err() {
                        break;
                    }
                    wake(&wake_slot);
                }
                Err(err) => {
                    let _ = tx.send(Err(err));
                    wake(&wake_slot);
                    break;
                }
            }
        }
    });
    PipeReader {
        rx,
        buf: Vec::new(),
        pos: 0,
        waker,
        eof: false,
    }
}

#[cfg(windows)]
impl tokio::io::AsyncRead for PipeReader {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        out: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.eof {
            return std::task::Poll::Ready(Ok(()));
        }
        if self.pos >= self.buf.len() {
            match recv_chunk(&self.rx, &self.waker, cx) {
                std::task::Poll::Pending => return std::task::Poll::Pending,
                std::task::Poll::Ready(Ok(None)) => {
                    self.eof = true;
                    return std::task::Poll::Ready(Ok(()));
                }
                std::task::Poll::Ready(Ok(Some(chunk))) => {
                    self.buf = chunk;
                    self.pos = 0;
                }
                std::task::Poll::Ready(Err(err)) => return std::task::Poll::Ready(Err(err)),
            }
        }
        let n = (self.buf.len() - self.pos).min(out.remaining());
        out.put_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        std::task::Poll::Ready(Ok(()))
    }
}

/// Bytes written to a child pipe on a background thread.
#[cfg(windows)]
struct PipeWriter {
    tx: std::sync::mpsc::SyncSender<Vec<u8>>,
    waker: Arc<Mutex<Option<std::task::Waker>>>,
}

#[cfg(windows)]
fn spawn_writer(mut file: std::fs::File) -> PipeWriter {
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(32);
    let waker = Arc::new(Mutex::new(None));
    let wake_slot = Arc::clone(&waker);
    std::thread::spawn(move || {
        while let Ok(chunk) = rx.recv() {
            wake(&wake_slot);
            if chunk.is_empty() || std::io::Write::write_all(&mut file, &chunk).is_err() {
                break;
            }
            let _ = std::io::Write::flush(&mut file);
        }
    });
    PipeWriter { tx, waker }
}

#[cfg(windows)]
impl tokio::io::AsyncWrite for PipeWriter {
    fn poll_write(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        if buf.is_empty() {
            return std::task::Poll::Ready(Ok(0));
        }
        match self.tx.try_send(buf.to_vec()) {
            Ok(()) => std::task::Poll::Ready(Ok(buf.len())),
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => std::task::Poll::Ready(Err(
                std::io::Error::new(std::io::ErrorKind::BrokenPipe, "child stdin closed"),
            )),
            Err(std::sync::mpsc::TrySendError::Full(_)) => {
                if let Ok(mut slot) = self.waker.lock() {
                    *slot = Some(cx.waker().clone());
                }
                match self.tx.try_send(buf.to_vec()) {
                    Ok(()) => std::task::Poll::Ready(Ok(buf.len())),
                    Err(std::sync::mpsc::TrySendError::Full(_)) => std::task::Poll::Pending,
                    Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                        std::task::Poll::Ready(Err(std::io::Error::new(
                            std::io::ErrorKind::BrokenPipe,
                            "child stdin closed",
                        )))
                    }
                }
            }
        }
    }

    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }

    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let _ = self.tx.try_send(Vec::new());
        std::task::Poll::Ready(Ok(()))
    }
}

#[cfg(windows)]
fn recv_chunk(
    rx: &std::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>,
    waker: &Mutex<Option<std::task::Waker>>,
    cx: &mut std::task::Context<'_>,
) -> std::task::Poll<std::io::Result<Option<Vec<u8>>>> {
    match rx.try_recv() {
        Ok(Ok(chunk)) if chunk.is_empty() => std::task::Poll::Ready(Ok(None)),
        Ok(Ok(chunk)) => std::task::Poll::Ready(Ok(Some(chunk))),
        Ok(Err(err)) => std::task::Poll::Ready(Err(err)),
        Err(std::sync::mpsc::TryRecvError::Disconnected) => std::task::Poll::Ready(Ok(None)),
        Err(std::sync::mpsc::TryRecvError::Empty) => {
            if let Ok(mut slot) = waker.lock() {
                *slot = Some(cx.waker().clone());
            }
            match rx.try_recv() {
                Ok(Ok(chunk)) if chunk.is_empty() => std::task::Poll::Ready(Ok(None)),
                Ok(Ok(chunk)) => std::task::Poll::Ready(Ok(Some(chunk))),
                Ok(Err(err)) => std::task::Poll::Ready(Err(err)),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    std::task::Poll::Ready(Ok(None))
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => std::task::Poll::Pending,
            }
        }
    }
}

#[cfg(windows)]
fn wake(slot: &Mutex<Option<std::task::Waker>>) {
    if let Ok(mut guard) = slot.lock() {
        if let Some(waker) = guard.take() {
            waker.wake();
        }
    }
}

/// One typed `SELECT 1` batch with a hash-bound proof, as the host would send.
fn select_one_request() -> AdapterExecuteRequest {
    let sql = "SELECT 1";
    let request = ExecuteRequest {
        operation_id: "conformance-select-one".into(),
        request_hash: String::new(),
        statements: vec![TypedDbStatement {
            sql: sql.into(),
            parameters: Vec::new(),
            kind: DbPlanStatementKind::Select,
            max_rows: 1,
            result_selection: DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        }],
        deadline_unix_ms: 0,
    };
    let envelope = AdapterExecuteRequest::new(request, GuestReceiptPersist::default())
        .with_proofs(vec![ResolvedStatement::bound_empty(sql)]);
    envelope.require_proofs().expect("proof bound to SELECT 1");
    envelope
}

/// Opens the guest's database adapter, runs `SELECT 1`, and returns the
/// capabilities plus the single statement result.
async fn database_select_one(client: &PluginClient) -> (DbCapabilities, StatementResult) {
    let opened = client
        .open(
            &Invocation {
                id: "database".into(),
                ..Default::default()
            },
            HostBindings::default(),
        )
        .await
        .expect("open");
    let adapter = opened
        .database_adapter
        .expect("guest exports `databaseAdapter`");
    let session = adapter.open_session().await.expect("open_session");
    let capabilities = session.capabilities().await.expect("capabilities");
    let reply = session
        .execute(select_one_request())
        .await
        .expect("execute SELECT 1");
    assert_eq!(reply.operation_id, "conformance-select-one");
    assert_eq!(reply.statements.len(), 1, "one statement result");
    let result = reply.statements.into_iter().next().expect("one result");
    assert_eq!(result.rows.len(), 1, "SELECT 1 yields one row");
    assert_eq!(result.rows[0].values, vec![DbValue::Int64(1)]);
    session.close().await.expect("close");
    (capabilities, result)
}

#[tokio::test(flavor = "current_thread")]
async fn native_behind_workerd_sqlite_database_vectors() {
    let Some(workerd) = find_workerd() else {
        panic!(
            "pinned workerd binary missing; run `cargo ensure-workerd`. Do not set BOOKCLERK_SKIP_WORKERD."
        );
    };
    let Some(guest) = find_sqlite_guest() else {
        panic!(
            "bookclerk-plugin-database-sqlite missing; run `cargo build -p bookclerk-plugin-database-sqlite`"
        );
    };
    let tmp = tempfile::tempdir().expect("tmpdir");
    let root = tmp.path().join("plugin");
    create_dir_test(&root);
    std::fs::write(
        root.join("plugin.toml"),
        r#"api_version = 3
id = "sqlite"
runtime = "native"
command = "./bookclerk-plugin-database-sqlite"
entrypoints = ["databaseAdapter"]

[capabilities.network]
mode = "deny"
"#,
    )
    .expect("plugin.toml");
    let direct_db = tmp.path().join("direct.sqlite");
    let workerd_db = tmp.path().join("workerd.sqlite");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let mut direct = Command::new(&guest)
                .env("BOOKCLERK_SQLITE_PATH", &direct_db)
                .env("TMPDIR", tmp.path())
                .env("HOME", tmp.path())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .kill_on_drop(true)
                .spawn()
                .expect("spawn sqlite guest");
            let stdin = direct.stdin.take().expect("stdin");
            let stdout = direct.stdout.take().expect("stdout");
            let (direct_client, rpc) = connect_plugin(stdout, stdin, 64 * 1024);
            tokio::task::spawn_local(rpc);
            let direct_desc =
                tokio::time::timeout(Duration::from_secs(30), direct_client.describe())
                    .await
                    .expect("direct describe timed out")
                    .expect("direct describe");
            let (direct_caps, direct_result) = database_select_one(&direct_client).await;
            let _ = direct.kill().await;

            let mut child = spawn_native_behind_workerd(
                &workerd,
                &root,
                &guest,
                tmp.path(),
                &[("BOOKCLERK_SQLITE_PATH", workerd_db.as_path())],
            );
            let stdin = child.gateway.stdin.take().expect("stdin");
            let stdout = child.gateway.stdout.take().expect("stdout");
            let (client, rpc) = connect_plugin(stdout, stdin, 64 * 1024);
            tokio::task::spawn_local(rpc);
            let desc = tokio::time::timeout(Duration::from_secs(90), client.describe())
                .await
                .expect("describe timed out — native-behind-workerd sqlite failed to start")
                .expect("describe");
            assert_eq!(desc.api_version, PRODUCT_API_VERSION);
            assert_eq!(desc.id, "sqlite");
            assert_eq!(desc.id, direct_desc.id, "manifest and guest agree on id");
            let (caps, result) = database_select_one(&client).await;
            assert_eq!(caps, direct_caps, "capabilities identical on both paths");
            assert_eq!(
                result.rows, direct_result.rows,
                "rows identical on both paths"
            );
            assert_eq!(
                result.columns, direct_result.columns,
                "columns identical on both paths"
            );
            let _ = child.kill().await;
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn native_behind_workerd_open_nulls_undeclared_entrypoints() {
    let Some(workerd) = find_workerd() else {
        panic!(
            "pinned workerd binary missing; run `cargo ensure-workerd`. Do not set BOOKCLERK_SKIP_WORKERD."
        );
    };
    let Some(guest) = find_local_guest() else {
        panic!(
            "bookclerk-plugin-destination-local missing; run `cargo build -p bookclerk-plugin-destination-local`"
        );
    };
    let tmp = tempfile::tempdir().expect("tmpdir");
    let root = tmp.path().join("plugin");
    create_dir_test(&root);
    std::fs::write(
        root.join("plugin.toml"),
        r#"api_version = 3
id = "local"
runtime = "native"
command = "./bookclerk-plugin-destination-local"
entrypoints = ["cli"]

[capabilities.network]
mode = "deny"
"#,
    )
    .expect("plugin.toml");
    let out = tmp.path().join("out");
    create_dir_test(&out);
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let mut child = spawn_native_behind_workerd(
                &workerd,
                &root,
                &guest,
                tmp.path(),
                &[("BOOKCLERK_OUTPUT_LOCAL_ROOT", out.as_path())],
            );
            let stdin = child.gateway.stdin.take().expect("stdin");
            let stdout = child.gateway.stdout.take().expect("stdout");
            let (client, rpc) = connect_plugin(stdout, stdin, 64 * 1024);
            tokio::task::spawn_local(rpc);
            let desc = tokio::time::timeout(Duration::from_secs(90), client.describe())
                .await
                .expect("describe timed out — native-behind-workerd failed to start")
                .expect("describe");
            assert_eq!(
                desc.capabilities.entrypoints,
                vec![Entrypoint::Cli],
                "manifest is authoritative on entrypoints"
            );
            let opened = client
                .open(
                    &Invocation {
                        id: "undeclared".into(),
                        ..Default::default()
                    },
                    HostBindings::default(),
                )
                .await
                .expect("open");
            assert!(
                opened.storage.is_none(),
                "storage is nulled when the manifest does not declare it"
            );
            assert!(
                opened.job_runner.is_none(),
                "jobRunner is nulled without jobs or storage in the manifest"
            );
            assert!(opened.cli.is_none(), "guest exports no cli");
            let _ = child.kill().await;
        })
        .await;
}

/// Spawns the workerd author launcher over `fixture`, connects the Cap'n
/// control plane, and pins `describe()` to the manifest id. Call inside a
/// `LocalSet`.
async fn spawn_author(
    workerd: &Path,
    fixture: &Path,
    tmp: &Path,
    expect_id: &str,
) -> (tokio::process::Child, PluginClient) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_bookclerk-workerd"))
        .env("BOOKCLERK_PLUGIN_ROOT", fixture)
        .env("BOOKCLERK_WORKERD_BIN", workerd)
        .env("TMPDIR", tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn bookclerk-workerd");
    let stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let (client, rpc) = connect_plugin(stdout, stdin, 64 * 1024);
    tokio::task::spawn_local(rpc);
    let desc = tokio::time::timeout(Duration::from_secs(90), client.describe())
        .await
        .expect("describe timed out")
        .expect("describe");
    assert_eq!(desc.api_version, PRODUCT_API_VERSION);
    assert_eq!(desc.id, expect_id);
    (child, client)
}

fn require_workerd() -> PathBuf {
    find_workerd().unwrap_or_else(|| {
        panic!(
            "pinned workerd binary missing; run `cargo ensure-workerd`. Do not set BOOKCLERK_SKIP_WORKERD."
        )
    })
}

/// Native twin of the `storefront` + `stream` author fixtures, built beside
/// the launcher (`[[bin]] bookclerk-workerd-native-fixture`).
fn native_fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_bookclerk-workerd-native-fixture"))
}

/// Manifest directory of the native fixture (`tests/fixtures/native`).
fn native_fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/native")
}

/// Connects directly to the native fixture's stdio (diagnostic transport)
/// and pins `describe()`. Call inside a `LocalSet`.
async fn spawn_native_fixture_direct(tmp: &Path) -> (tokio::process::Child, PluginClient) {
    let mut child = Command::new(native_fixture())
        .env("TMPDIR", tmp)
        .env("HOME", tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()
        .expect("spawn native fixture");
    let stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let (client, rpc) = connect_plugin(stdout, stdin, 64 * 1024);
    tokio::task::spawn_local(rpc);
    let desc = tokio::time::timeout(Duration::from_secs(30), client.describe())
        .await
        .expect("describe timed out")
        .expect("describe");
    assert_eq!(desc.api_version, PRODUCT_API_VERSION);
    assert_eq!(desc.id, "native_fixture");
    (child, client)
}

/// Spawns the native fixture behind the `bookclerk-workerd` front door
/// (typed passthrough) and pins `describe()`. Call inside a `LocalSet`.
async fn spawn_native_fixture_behind_workerd(
    workerd: &Path,
    tmp: &Path,
) -> (NativeBehind, PluginClient) {
    let mut child =
        spawn_native_behind_workerd(workerd, &native_fixture_root(), &native_fixture(), tmp, &[]);
    let stdin = child.gateway.stdin.take().expect("stdin");
    let stdout = child.gateway.stdout.take().expect("stdout");
    let (client, rpc) = connect_plugin(stdout, stdin, 64 * 1024);
    tokio::task::spawn_local(rpc);
    let desc = tokio::time::timeout(Duration::from_secs(90), client.describe())
        .await
        .expect("describe timed out — native-behind-workerd fixture failed to start")
        .expect("describe");
    assert_eq!(desc.api_version, PRODUCT_API_VERSION);
    assert_eq!(desc.id, "native_fixture");
    (child, client)
}

/// Every `ContentSource` / `PluginCli` method travels as one typed `/invoke`
/// round trip: partial author objects land as defaults, `null` optional
/// results land as `None`, and thrown `PluginError`s keep their wire code.
#[tokio::test(flavor = "current_thread")]
async fn workerd_author_storefront_vectors() {
    let workerd = require_workerd();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/storefront");
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (mut child, client) =
                spawn_author(&workerd, &fixture, tmp.path(), "storefront_fixture").await;
            storefront_vectors(&client, false).await;
            let _ = child.kill().await;
        })
        .await;
}

/// A fetched file's body opens in the isolate on the host's first read, and
/// one that fails there reaches the host with its own code and details, so
/// a throttled store keeps its retry delay through the launcher.
#[tokio::test(flavor = "current_thread")]
async fn workerd_fetched_files_stream_and_keep_their_errors() {
    let workerd = require_workerd();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/storefront");
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (mut child, client) =
                spawn_author(&workerd, &fixture, tmp.path(), "storefront_fixture").await;
            let opened = client
                .open(
                    &Invocation {
                        id: "storefront".into(),
                        ..Default::default()
                    },
                    HostBindings::default(),
                )
                .await
                .expect("open");
            let storefront = opened.storefront.expect("storefront entrypoint");
            let mut fetched = storefront
                .fetch_title(bookclerk_plugin_abi::FetchTitleParams::default())
                .await
                .expect("fetchTitle");
            assert_eq!(fetched.files.len(), 2);
            let mut first = std::mem::take(&mut fetched.files[0].body)
                .open()
                .await
                .expect("open part-0001");
            let mut bytes = Vec::new();
            first.read_to_end(&mut bytes).await.expect("read part-0001");
            assert_eq!(bytes, b"ok");

            let mut second = std::mem::take(&mut fetched.files[1].body)
                .open()
                .await
                .expect("open part-0002");
            let err = second
                .read_to_end(&mut Vec::new())
                .await
                .expect_err("part-0002 fails");
            let err = err
                .into_inner()
                .expect("an error with a source")
                .downcast::<PluginError>()
                .expect("the isolate's error");
            assert_eq!(err.code, PluginErrorCode::RateLimited, "{err}");
            assert_eq!(err.retry_after(), Some(Duration::from_secs(30)));
            let _ = child.kill().await;
        })
        .await;
}

/// The same storefront / CLI vectors through the launcher's typed Cap'n
/// Proto passthrough to the native fixture (no JavaScript on the path).
#[tokio::test(flavor = "current_thread")]
async fn native_behind_workerd_storefront_vectors() {
    let workerd = require_workerd();
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (mut child, client) =
                spawn_native_fixture_behind_workerd(&workerd, tmp.path()).await;
            storefront_vectors(&client, true).await;
            let _ = child.kill().await;
        })
        .await;
}

/// The same storefront / CLI vectors over the diagnostic direct transport.
#[tokio::test(flavor = "current_thread")]
async fn direct_capnp_storefront_vectors() {
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (mut child, client) = spawn_native_fixture_direct(tmp.path()).await;
            storefront_vectors(&client, true).await;
            let _ = child.kill().await;
        })
        .await;
}

/// Shared storefront + CLI contract vectors. `exports_jobs` is true for the
/// native fixture, whose manifest also declares `[triggers] jobs`.
async fn storefront_vectors(client: &PluginClient, exports_jobs: bool) {
    let opened = client
        .open(
            &Invocation {
                id: "storefront".into(),
                ..Default::default()
            },
            HostBindings::default(),
        )
        .await
        .expect("open");
    assert!(opened.storage.is_none(), "storage is not declared");
    assert!(opened.event_consumer.is_none(), "no event consumer");
    assert_eq!(
        opened.job_runner.is_some(),
        exports_jobs,
        "job runner follows the manifest's `[triggers] jobs`"
    );
    assert!(opened.database_adapter.is_none(), "no database adapter");
    assert!(opened.remote_library.is_none(), "no remote library");
    assert!(opened.oidc.is_none(), "no oidc");
    let storefront = opened.storefront.expect("storefront entrypoint");
    let cli = opened.cli.expect("cli entrypoint");

    let health = storefront.health().await.expect("health");
    assert!(health.ok);
    assert!(
        health.detail.starts_with("env="),
        "author env reaches the named entrypoint: {}",
        health.detail
    );
    assert_eq!(
        storefront.diagnose().await.expect("diagnose"),
        vec!["line one".to_string(), "line two".to_string()]
    );

    let accounts = storefront.list_accounts().await.expect("listAccounts");
    assert_eq!(accounts.len(), 2);
    assert_eq!(accounts[0].account_id, "acct-1");
    assert_eq!(accounts[0].label.as_deref(), Some("One"));
    assert!(accounts[0].scan_enabled);
    assert_eq!(accounts[1].marketplace, "uk");
    assert_eq!(accounts[1].label, None, "absent optional text is None");
    assert!(!accounts[1].scan_enabled, "absent bool is the default");

    let hits = storefront
        .search_catalog(SearchCatalogParams {
            query: "dune".into(),
            limit: 5,
            page: 2,
            ..Default::default()
        })
        .await
        .expect("searchCatalog");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].product_id, "hit:dune:5:2");
    assert_eq!(hits[0].title, "dune");
    assert_eq!(hits[0].credits[0].name, "A. Author");
    assert_eq!(
        hits[0].credits[0].role,
        bookclerk_plugin_abi::CreditRole::Author
    );
    assert_eq!(hits[0].credits.len(), 1);

    assert_eq!(
        storefront
            .purchase_hint(PurchaseHintParams::default())
            .await
            .expect("purchaseHint"),
        None,
        "author `null` is `found = false`"
    );
    assert_eq!(
        storefront
            .catalog_detail(CatalogDetailParams {
                product_id: "missing".into(),
                ..Default::default()
            })
            .await
            .expect("catalogDetail missing"),
        None
    );
    let detail = storefront
        .catalog_detail(CatalogDetailParams {
            product_id: "p1".into(),
            ..Default::default()
        })
        .await
        .expect("catalogDetail")
        .expect("found");
    assert_eq!(detail.product_id, "p1");
    assert_eq!(detail.title, "Detail p1");

    storefront
        .revoke_account(RevokeAccountParams {
            account_id: "a1".into(),
            credentials: Some(b"{}".to_vec()),
        })
        .await
        .expect("revokeAccount");
    let err = storefront
        .revoke_account(RevokeAccountParams {
            account_id: "a1".into(),
            credentials: None,
        })
        .await
        .expect_err("revokeAccount without credentials");
    assert_eq!(err.code, PluginErrorCode::Unauthorized);

    let err = storefront
        .login(LoginParams {
            marketplace: "us".into(),
            ..Default::default()
        })
        .await
        .expect_err("login fails");
    assert_eq!(err.code, PluginErrorCode::Unauthorized);
    assert_eq!(err.message, "no credentials for us");

    let schema = cli.describe().await.expect("cli describe");
    assert_eq!(schema.commands.len(), 1);
    assert_eq!(schema.commands[0].name, "echo");
    assert_eq!(
        schema.commands[0].about.as_deref(),
        Some("Echo the arguments")
    );
    let out = cli
        .invoke(CliInvokeParams {
            command: "echo".into(),
            args: vec![
                CliArg {
                    name: "a".into(),
                    value: "1".into(),
                },
                CliArg {
                    name: "b".into(),
                    value: "2".into(),
                },
            ],
        })
        .await
        .expect("cli invoke");
    assert_eq!(out.exit_code, 3);
    assert_eq!(out.stdout, "echo:a=1;b=2");
    assert_eq!(out.stderr, "");
}

/// Host-side capabilities the job test grants to the author.
#[derive(Default)]
struct MemoryObjects {
    objects: Mutex<std::collections::BTreeMap<String, Vec<u8>>>,
}

#[async_trait::async_trait(?Send)]
impl Source for MemoryObjects {
    async fn open(&self, key: &str) -> bookclerk_plugin_abi::Result<ReadResult> {
        let bytes = self
            .objects
            .lock()
            .expect("objects")
            .get(key)
            .cloned()
            .ok_or_else(|| PluginError::not_found(format!("no object {key}")))?;
        Ok(ReadResult {
            meta: ObjectMetadata {
                key: key.into(),
                size: bytes.len() as u64,
                content_type: Some("text/plain".into()),
                ..ObjectMetadata::default()
            },
            body: Box::pin(std::io::Cursor::new(bytes)),
        })
    }
}

#[async_trait::async_trait(?Send)]
impl Destination for MemoryObjects {
    async fn head(&self, key: &str) -> bookclerk_plugin_abi::Result<Option<ObjectMetadata>> {
        Ok(self
            .objects
            .lock()
            .expect("objects")
            .get(key)
            .map(|bytes| ObjectMetadata {
                key: key.into(),
                size: bytes.len() as u64,
                ..ObjectMetadata::default()
            }))
    }

    async fn list(&self, _options: ListOptions) -> bookclerk_plugin_abi::Result<ListPage> {
        Err(PluginError::unsupported("list"))
    }

    async fn get(
        &self,
        key: &str,
        _range: Option<ByteRange>,
    ) -> bookclerk_plugin_abi::Result<ReadResult> {
        Source::open(self, key).await
    }

    async fn put(
        &self,
        key: &str,
        mut body: std::pin::Pin<Box<dyn tokio::io::AsyncRead + Send>>,
        _options: WriteOptions,
    ) -> bookclerk_plugin_abi::Result<PutResult> {
        let mut bytes = Vec::new();
        body.read_to_end(&mut bytes)
            .await
            .map_err(|err| PluginError::internal(err.to_string()))?;
        let n = bytes.len() as u64;
        self.objects
            .lock()
            .expect("objects")
            .insert(key.into(), bytes);
        Ok(PutResult {
            key: key.into(),
            bytes_written: n,
            ..PutResult::default()
        })
    }

    async fn copy(&self, _from: &str, _to: &str) -> bookclerk_plugin_abi::Result<CopyResult> {
        Err(PluginError::unsupported("copy"))
    }

    async fn delete(&self, key: &str) -> bookclerk_plugin_abi::Result<()> {
        self.objects.lock().expect("objects").remove(key);
        Ok(())
    }
}

/// Records `(percent, message)` reports.
#[derive(Default)]
struct RecordingProgress {
    reports: Mutex<Vec<(u32, String)>>,
}

#[async_trait::async_trait(?Send)]
impl ProgressSink for RecordingProgress {
    async fn report(&self, percent: f32, message: &str) -> bookclerk_plugin_abi::Result<()> {
        self.reports
            .lock()
            .expect("reports")
            .push((percent.round() as u32, message.into()));
        Ok(())
    }
}

/// Cancellation flag the test flips while the author is waiting.
#[derive(Default)]
struct FlagCancel {
    cancelled: std::sync::atomic::AtomicBool,
}

#[async_trait::async_trait(?Send)]
impl Cancellation for FlagCancel {
    async fn poll(&self) -> bookclerk_plugin_abi::Result<bool> {
        Ok(self.cancelled.load(std::sync::atomic::Ordering::SeqCst))
    }
}

fn job_invocation(id: &str, payload: serde_json::Value) -> JobInvocation {
    JobInvocation {
        payload_schema_version: 1,
        invocation_id: id.into(),
        command_type: "stream_copy".into(),
        payload_json: payload.to_string(),
        idempotency_key: format!("idem-{id}"),
        attempt: 1,
        correlation_id: String::new(),
        causation_id: None,
        deadline_unix_ms: 0,
        checkpoint: None,
        invocation_sequence: 0,
        step_id: None,
    }
}

/// `JobRunner.job` carries the four granted capabilities in the Cap'n
/// capability table; the author reads the source, writes the destination,
/// reports progress, and observes host cancellation through `job.signal`.
#[tokio::test(flavor = "current_thread")]
async fn workerd_author_job_vectors() {
    let workerd = require_workerd();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/stream");
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (mut child, client) =
                spawn_author(&workerd, &fixture, tmp.path(), "stream_fixture").await;
            job_vectors(&client).await;
            let _ = child.kill().await;
        })
        .await;
}

/// The same job vectors through the launcher's typed passthrough: the four
/// granted capabilities are forwarded to the native guest as Cap'n Proto
/// capabilities and progress / cancellation round-trip without JavaScript.
#[tokio::test(flavor = "current_thread")]
async fn native_behind_workerd_job_vectors() {
    let workerd = require_workerd();
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (mut child, client) =
                spawn_native_fixture_behind_workerd(&workerd, tmp.path()).await;
            job_vectors(&client).await;
            let _ = child.kill().await;
        })
        .await;
}

/// The same job vectors over the diagnostic direct transport.
#[tokio::test(flavor = "current_thread")]
async fn direct_capnp_job_vectors() {
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (mut child, client) = spawn_native_fixture_direct(tmp.path()).await;
            job_vectors(&client).await;
            let _ = child.kill().await;
        })
        .await;
}

/// Shared `JobRunner.job` contract vectors: a stream copy through the granted
/// source / destination with ordered progress, then a run the host cancels.
async fn job_vectors(client: &PluginClient) {
    let opened = client
        .open(
            &Invocation {
                id: "job-1".into(),
                account_id: "acct".into(),
                ..Default::default()
            },
            HostBindings::default(),
        )
        .await
        .expect("open");
    let runner = opened.job_runner.expect("job runner");

    let input = Arc::new(MemoryObjects::default());
    input
        .objects
        .lock()
        .expect("objects")
        .insert("in/a".into(), b"abc".to_vec());
    let output = Arc::new(MemoryObjects::default());
    let progress = Arc::new(RecordingProgress::default());
    let outcome = runner
        .job(
            &job_invocation(
                "copy-1",
                serde_json::json!({ "from": "in/a", "to": "out/a" }),
            ),
            Arc::clone(&input) as Arc<dyn Source>,
            Arc::clone(&output) as Arc<dyn Destination>,
            Arc::clone(&progress) as Arc<dyn ProgressSink>,
            Arc::new(FlagCancel::default()) as Arc<dyn Cancellation>,
        )
        .await
        .expect("job");
    assert_eq!(
        outcome,
        JobOutcome::Completed {
            message: "copied in/a -> out/a".into(),
            bytes_copied: 3,
        }
    );
    assert_eq!(
        output.objects.lock().expect("objects").get("out/a"),
        Some(&b"abc".to_vec()),
        "bytes crossed source → author → destination"
    );
    assert_eq!(
        *progress.reports.lock().expect("reports"),
        vec![
            (0, "opening".to_string()),
            (10, "copying".to_string()),
            (100, "done".to_string()),
        ]
    );

    let cancel = Arc::new(FlagCancel::default());
    let progress = Arc::new(RecordingProgress::default());
    let flip = {
        let cancel = Arc::clone(&cancel);
        let progress = Arc::clone(&progress);
        async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
            while progress.reports.lock().expect("reports").is_empty() {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "author never reported it was waiting"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            cancel
                .cancelled
                .store(true, std::sync::atomic::Ordering::SeqCst);
        }
    };
    let invocation = job_invocation("cancel-1", serde_json::json!({ "awaitCancel": true }));
    let run = runner.job(
        &invocation,
        Arc::clone(&input) as Arc<dyn Source>,
        Arc::clone(&output) as Arc<dyn Destination>,
        Arc::clone(&progress) as Arc<dyn ProgressSink>,
        Arc::clone(&cancel) as Arc<dyn Cancellation>,
    );
    let (outcome, ()) = tokio::join!(run, flip);
    assert_eq!(
        outcome.expect("cancelled run still yields an outcome"),
        JobOutcome::Cancelled {
            message: "host cancelled the copy".into(),
        },
        "a thrown `cancelled` error is the cancelled outcome"
    );
    assert_eq!(
        progress.reports.lock().expect("reports")[0],
        (0, "waiting for cancel".to_string())
    );
}

/// Host half of `env.SOCKETS` that records what the guest asks for.
#[derive(Default)]
struct RecordingSockets {
    calls: Mutex<Vec<String>>,
}

#[async_trait::async_trait(?Send)]
impl Sockets for RecordingSockets {
    async fn connect(
        &self,
        _request: SocketConnectRequest,
    ) -> bookclerk_plugin_abi::Result<SocketInfo> {
        Err(PluginError::unsupported("connect"))
    }

    async fn send(&self, socket: String, frame: SocketFrame) -> bookclerk_plugin_abi::Result<()> {
        let call = format!("send {socket} {frame:?}");
        self.calls.lock().expect("calls").push(call);
        Ok(())
    }

    async fn close(
        &self,
        _socket: String,
        _code: u16,
        _reason: String,
    ) -> bookclerk_plugin_abi::Result<()> {
        Ok(())
    }

    async fn set_attachment(
        &self,
        _socket: String,
        _attachment: Vec<u8>,
    ) -> bookclerk_plugin_abi::Result<()> {
        Ok(())
    }

    async fn list(&self) -> bookclerk_plugin_abi::Result<Vec<SocketInfo>> {
        Ok(Vec::new())
    }

    async fn set_heartbeat(
        &self,
        socket: String,
        heartbeat: SocketHeartbeat,
    ) -> bookclerk_plugin_abi::Result<()> {
        let call = format!(
            "beat {socket} {} {:?} {:?} {:?}",
            heartbeat.interval_ms, heartbeat.frame, heartbeat.acks, heartbeat.requests
        );
        self.calls.lock().expect("calls").push(call);
        Ok(())
    }
}

/// A message on a pushed socket wakes the author's `webSocketMessage`, and
/// the heartbeat it sets there reaches the host.
#[tokio::test(flavor = "current_thread")]
async fn workerd_author_socket_message_vectors() {
    let workerd = require_workerd();
    let copy = fixture_copy("sockets", |manifest| format!("{manifest}\n[sockets]\n"));
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (mut child, client) =
                spawn_author(&workerd, copy.path(), tmp.path(), "sockets_fixture").await;
            let host = Arc::new(RecordingSockets::default());
            let opened = client
                .open(
                    &Invocation {
                        id: "socket".into(),
                        ..Default::default()
                    },
                    HostBindings {
                        sockets: Some(Arc::clone(&host) as Arc<dyn Sockets>),
                        ..HostBindings::default()
                    },
                )
                .await
                .expect("open");
            let handler = opened.socket_handler.expect("socket handler");
            handler
                .message(SocketMessage {
                    socket: "g1_a".into(),
                    frame: SocketFrame::Text("7".into()),
                    attachment: Vec::new(),
                })
                .await
                .expect("message");
            handler
                .closed(SocketClosed {
                    socket: "g1_a".into(),
                    ..Default::default()
                })
                .await
                .expect("closed");
            let beat = SocketFrame::Text(r#"{"type":"beat","seen":"7"}"#.into());
            let ack = SocketFrameMatch::Json(r#"{"type":"beat-ack"}"#.into());
            let calls = host.calls.lock().expect("calls").clone();
            assert_eq!(
                calls,
                vec![
                    format!("beat g1_a 30000 {beat:?} [{ack:?}] []"),
                    format!("send g1_a {:?}", SocketFrame::Text("echo 7".into())),
                ]
            );
            let _ = child.kill().await;
        })
        .await;
}

/// One `EventConsumer.event` call with a batch keeps one result per event in
/// delivery order.
#[tokio::test(flavor = "current_thread")]
async fn workerd_author_event_batch_vectors() {
    let workerd = require_workerd();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/events");
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (mut child, client) =
                spawn_author(&workerd, &fixture, tmp.path(), "events_fixture").await;
            let consumer = open_event_consumer(&client).await;
            let mut first = sample_event("book_acquired");
            first.event_id = "b1".into();
            let mut second = sample_event("test_retry");
            second.event_id = "b2".into();
            let mut third = sample_event("test_reject");
            third.event_id = "b3".into();
            let results = consumer
                .event(vec![first, second, third])
                .await
                .expect("batch");
            assert_eq!(
                results,
                vec![
                    EventResult::Ack,
                    EventResult::Retry {
                        retry_at_unix_ms: 1,
                        reason: "echo retry".into(),
                    },
                    EventResult::Reject {
                        reason: "echo reject".into(),
                    },
                ]
            );
            assert_eq!(
                consumer.event(Vec::new()).await.expect("empty batch"),
                Vec::<EventResult>::new(),
                "an empty batch yields no results"
            );
            let _ = child.kill().await;
        })
        .await;
}

/// `Database.openSession` exports an isolate-held session the launcher
/// addresses with `X-Bookclerk-Target`; sessions survive between `/invoke`
/// calls and `close` releases them.
#[tokio::test(flavor = "current_thread")]
async fn workerd_author_database_adapter_vectors() {
    let workerd = require_workerd();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/dbadapter");
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (mut child, client) =
                spawn_author(&workerd, &fixture, tmp.path(), "dbadapter_fixture").await;
            let (caps, result) = database_select_one(&client).await;
            assert!(caps.atomic_batch);
            assert_eq!(caps.max_binds, 32);
            assert_eq!(result.columns.len(), 1);
            assert_eq!(result.columns[0].name, "1");

            let opened = client
                .open(
                    &Invocation {
                        id: "database-2".into(),
                        ..Default::default()
                    },
                    HostBindings::default(),
                )
                .await
                .expect("open");
            let adapter = opened.database_adapter.expect("database adapter");
            let session = adapter.open_session().await.expect("second session");
            assert!(
                session
                    .bootstrap()
                    .await
                    .expect("bootstrap")
                    .engine
                    .starts_with("memory opened=2 closed=1 "),
                "sessions are isolate objects with their own lifecycle"
            );
            let err = session
                .execute(select_two_request())
                .await
                .expect_err("memory engine rejects anything but SELECT 1");
            assert_eq!(err.code, PluginErrorCode::Unsupported);
            session.close().await.expect("close");
            let after = session.execute(select_one_request()).await;
            assert!(
                after.is_err(),
                "a closed session is gone from the isolate: {after:?}"
            );
            let _ = child.kill().await;
        })
        .await;
}

/// An isolate adapter's streamed read leaves the isolate as it runs: the
/// frames pass one scalar and arrive as a `ByteSource` the launcher reads
/// from the bridge, in order, and a reader that stops early ends the query
/// in the isolate (its cursor stops and the read rolls back).
#[tokio::test(flavor = "current_thread")]
async fn workerd_author_database_adapter_streams_reads() {
    let workerd = require_workerd();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/dbadapter");
    let tmp = tempfile::tempdir().expect("tmpdir");
    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let (mut child, client) =
                spawn_author(&workerd, &fixture, tmp.path(), "dbadapter_fixture").await;
            let opened = client
                .open(
                    &Invocation {
                        id: "database-stream".into(),
                        ..Default::default()
                    },
                    HostBindings::default(),
                )
                .await
                .expect("open");
            let session = opened
                .database_adapter
                .expect("database adapter")
                .open_session()
                .await
                .expect("session");
            let caps = session.capabilities().await.expect("capabilities");
            assert_eq!(
                caps.max_streamed_result_bytes,
                64 * 1024 * 1024,
                "an isolate adapter's streamed budget reaches the host as advertised"
            );
            let limits = ExecuteStreamLimits::from_capabilities(&caps);

            let stream = session
                .execute_streamed(select_big_request("stream-whole"))
                .await
                .expect("executeStreamed");
            let bytes = stream.into_bytes(limits).await.expect("frames");
            assert!(
                bytes.len() > MAX_SCALAR_BYTES as usize,
                "the read passes one scalar: {} bytes",
                bytes.len()
            );
            let reply =
                bookclerk_plugin_abi::decode_execute_stream(&bytes, limits).expect("frames decode");
            assert_eq!(reply.operation_id, "stream-whole");
            let rows = &reply.statements[0].rows;
            assert_eq!(rows.len(), 4000, "every row arrives");
            for (i, row) in rows.iter().enumerate() {
                assert_eq!(
                    row.values[0],
                    DbValue::Int64(i as i64),
                    "rows arrive in order"
                );
            }
            // The read is tried inline first, stopped at one scalar and
            // rolled back, then run whole on the host's read.
            let count = |engine: &str, name: &str| -> u32 {
                engine
                    .split_whitespace()
                    .find_map(|part| part.strip_prefix(name)?.strip_prefix('='))
                    .and_then(|n| n.parse().ok())
                    .expect("engine count")
            };
            let engine = session.bootstrap().await.expect("bootstrap").engine;
            assert_eq!(
                count(&engine, "commits"),
                1,
                "a whole read commits: {engine}"
            );
            assert_eq!(
                count(&engine, "rollbacks"),
                1,
                "only the inline attempt rolls back: {engine}"
            );
            let inline_pages = count(&engine, "pages") - 40;
            assert!(
                (1..40).contains(&inline_pages),
                "the inline attempt stops at one scalar: {engine}"
            );

            let stream = session
                .execute_streamed(select_big_request("stream-abandoned"))
                .await
                .expect("executeStreamed");
            let before = session.bootstrap().await.expect("bootstrap").engine;
            let mut frames = stream.frames(limits);
            let first = frames.next().await.expect("a frame").expect("head");
            assert!(
                matches!(first, ExecuteStreamFrame::Head { .. }),
                "{first:?}"
            );
            drop(frames);
            // The isolate rolls the read back when the cancel reaches it;
            // when workerd ends the reading request first, it closes that
            // request's connections instead and the cursor simply stops.
            // Either way the read stops early and never commits.
            let pages = |engine: &str| count(engine, "pages") - count(&before, "pages");
            let rolled_back =
                |engine: &str| count(engine, "rollbacks") > count(&before, "rollbacks");
            let mut engine = session.bootstrap().await.expect("bootstrap").engine;
            for _ in 0..20 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let now = session.bootstrap().await.expect("bootstrap").engine;
                let settled = now == engine;
                engine = now;
                if rolled_back(&engine) || (settled && pages(&engine) > 0) {
                    break;
                }
            }
            assert!(
                engine.contains(" commits=1 "),
                "an abandoned read never commits: {engine}"
            );
            assert!(
                pages(&engine) < 40,
                "an abandoned read stops its cursor early: {engine} (before: {before})"
            );
            session.close().await.expect("close");
            let _ = child.kill().await;
        })
        .await;
}

/// A proven `SELECT big` the memory fixture streams through its cursor.
fn select_big_request(operation_id: &str) -> AdapterExecuteRequest {
    let sql = "SELECT big";
    let request = ExecuteRequest {
        operation_id: operation_id.into(),
        request_hash: String::new(),
        statements: vec![TypedDbStatement {
            sql: sql.into(),
            parameters: Vec::new(),
            kind: DbPlanStatementKind::Select,
            max_rows: 0,
            result_selection: DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        }],
        deadline_unix_ms: 0,
    };
    AdapterExecuteRequest::new(request, GuestReceiptPersist::default())
        .with_proofs(vec![ResolvedStatement::bound_empty(sql)])
}

/// A proven `SELECT 2` the memory fixture refuses.
fn select_two_request() -> AdapterExecuteRequest {
    let sql = "SELECT 2";
    let request = ExecuteRequest {
        operation_id: "conformance-select-two".into(),
        request_hash: String::new(),
        statements: vec![TypedDbStatement {
            sql: sql.into(),
            parameters: Vec::new(),
            kind: DbPlanStatementKind::Select,
            max_rows: 1,
            result_selection: DbResultSelection::Rows,
            parameter_sets: Vec::new(),
        }],
        deadline_unix_ms: 0,
    };
    AdapterExecuteRequest::new(request, GuestReceiptPersist::default())
        .with_proofs(vec![ResolvedStatement::bound_empty(sql)])
}

/// Partial measurement: gateway and guest only, and the guest is spawned with
/// `Command` rather than the production sibling jail. See
/// `bookclerk-plugin-host` `external_budget` for the acceptance harness.
///
/// Streams objects larger than a cgroup memory budget through native-behind-workerd
/// and lists more than 100,000 keys through that guest.
///
/// ```text
/// cargo test -p bookclerk-workerd --test conformance external_native_behind_workerd_budget -- --ignored --nocapture --test-threads=1
/// ```
#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
#[ignore = "cgroup memory budget for native-behind-workerd destination"]
async fn external_native_behind_workerd_budget() {
    use sha2::{Digest, Sha256};
    use std::io::Write as _;

    const BUDGET: u64 = 384 * 1024 * 1024;
    const SMALL: u64 = 32 * 1024 * 1024;
    const LARGE: u64 = BUDGET + 32 * 1024 * 1024;

    let Some(workerd) = find_workerd() else {
        panic!(
            "unsupported: pinned workerd binary missing. Command: cargo test -p bookclerk-workerd --test conformance external_native_behind_workerd_budget -- --ignored --nocapture --test-threads=1"
        );
    };
    let Some(guest) = find_local_guest() else {
        panic!(
            "unsupported: bookclerk-plugin-destination-local missing. Build it with cargo build -p bookclerk-plugin-destination-local -p bookclerk-workerd"
        );
    };
    let cgroup = PathBuf::from(format!(
        "/sys/fs/cgroup/bookclerk-ext-{}",
        std::process::id()
    ));
    if let Err(err) = std::fs::create_dir(&cgroup) {
        panic!(
            "unsupported: cannot create child cgroup {}: {err}. Refusing to count a missing measurement as zero.",
            cgroup.display()
        );
    }
    std::fs::write(cgroup.join("memory.max"), format!("{BUDGET}\n")).expect("memory.max");
    if cgroup.join("memory.swap.max").exists() {
        let _ = std::fs::write(cgroup.join("memory.swap.max"), "0\n");
    }

    let tmp = tempfile::tempdir().expect("tmpdir");
    let root = tmp.path().join("plugin");
    create_dir_test(&root);
    std::fs::copy(&guest, root.join("bookclerk-plugin-destination-local")).expect("copy guest");
    std::fs::write(
        root.join("plugin.toml"),
        r#"api_version = 3
id = "local"
runtime = "native"
command = "./bookclerk-plugin-destination-local"
entrypoints = ["storage"]

[capabilities.network]
mode = "deny"
"#,
    )
    .expect("plugin.toml");
    let out = tmp.path().join("out");
    create_dir_test(&out);
    let started = std::time::Instant::now();
    let local = tokio::task::LocalSet::new();
    let report = local
        .run_until(async {
            let mut child = spawn_native_behind_workerd(
                &workerd,
                &root,
                &guest,
                tmp.path(),
                &[("BOOKCLERK_OUTPUT_LOCAL_ROOT", out.as_path())],
            );
            if let Some(pid) = child.gateway.id() {
                std::fs::write(cgroup.join("cgroup.procs"), pid.to_string())
                    .expect("move workerd into cgroup");
            }
            if let Some(pid) = child._guest.id() {
                std::fs::write(cgroup.join("cgroup.procs"), pid.to_string())
                    .expect("move guest into cgroup");
            }
            let stdin = child.gateway.stdin.take().expect("stdin");
            let stdout = child.gateway.stdout.take().expect("stdout");
            let (client, rpc) = connect_plugin(stdout, stdin, 64 * 1024);
            tokio::task::spawn_local(rpc);
            let desc = tokio::time::timeout(Duration::from_secs(90), client.describe())
                .await
                .expect("describe timed out")
                .expect("describe");
            assert_eq!(desc.id, "local");
            let dest = open_storage(&client, "budget").await;
            let small_put = dest
                .put(
                    "small.bin",
                    Box::pin(ZeroReader { left: SMALL }),
                    WriteOptions {
                        content_length: Some(SMALL),
                        ..WriteOptions::default()
                    },
                )
                .await
                .expect("small put");
            let small_peak = std::fs::read_to_string(cgroup.join("memory.peak"))
                .ok()
                .and_then(|text| text.trim().parse::<u64>().ok());
            let large_put = dest
                .put(
                    "large.bin",
                    Box::pin(ZeroReader { left: LARGE }),
                    WriteOptions {
                        content_length: Some(LARGE),
                        ..WriteOptions::default()
                    },
                )
                .await
                .expect("large put");
            let large_peak = std::fs::read_to_string(cgroup.join("memory.peak"))
                .expect("memory.peak")
                .trim()
                .parse::<u64>()
                .expect("memory.peak number");
            assert!(
                large_peak <= BUDGET,
                "cgroup peak {large_peak} exceeded budget {BUDGET}"
            );
            let large_path = out.join("large.bin");
            let mut file = std::fs::File::open(&large_path).expect("large object");
            let mut hasher = Sha256::new();
            let mut buf = [0u8; 64 * 1024];
            let mut hashed = 0u64;
            loop {
                let n = std::io::Read::read(&mut file, &mut buf).expect("read dest");
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                hashed += n as u64;
            }
            assert_eq!(hashed, LARGE);
            let digest = hasher.finalize();
            assert_eq!(small_put.sha256.as_deref(), Some(zero_digest(SMALL).as_slice()));
            assert_eq!(large_put.sha256.as_deref(), Some(digest.as_slice()));

            for index in 0..100_001 {
                let path = out.join("bulk").join(format!("k{index:06}.txt"));
                if index == 0 {
                    std::fs::create_dir_all(path.parent().expect("parent")).unwrap();
                }
                std::fs::write(&path, b"x").unwrap();
            }
            let mut seen = 0u64;
            let mut pages = 0u32;
            let mut cursor = None;
            loop {
                let page = dest
                    .list(ListOptions {
                        prefix: "bulk/".into(),
                        cursor: cursor.clone(),
                        limit: 256, ..Default::default() })
                    .await
                    .expect("list page");
                pages += 1;
                seen += page.objects.len() as u64;
                match page.next_cursor {
                    Some(next) => cursor = Some(next),
                    None => break,
                }
            }
            assert_eq!(seen, 100_001);
            assert!(pages > 1, "100k keys must span pages, got {pages}");
            let index_dir = out.join(".bookclerk-list-index");
            assert!(index_dir.is_dir(), "list index was not built under the root");
            child.kill().await;
            format!(
                "budget={BUDGET} small={SMALL} small_peak={small_peak:?} large={LARGE} large_peak={large_peak} pages={pages} elapsed_ms={}",
                started.elapsed().as_millis()
            )
        })
        .await;
    if let Some(dir) = std::env::var_os("BOOKCLERK_RESOURCE_ARTIFACT_DIR") {
        let artifact = PathBuf::from(dir).join("external-bounds-partial.txt");
        if let Some(parent) = artifact.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut file) = std::fs::File::create(&artifact) {
            writeln!(
                file,
                "partial=gateway-and-guest-only command-spawn\n{report}"
            )
            .ok();
        }
    }
    eprintln!("partial=gateway-and-guest-only command-spawn {report}");
    let _ = std::fs::remove_dir(&cgroup);
}

#[cfg(unix)]
struct ZeroReader {
    left: u64,
}

#[cfg(unix)]
impl tokio::io::AsyncRead for ZeroReader {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.left == 0 || buf.remaining() == 0 {
            return std::task::Poll::Ready(Ok(()));
        }
        let n = std::cmp::min(self.left, buf.remaining() as u64) as usize;
        let zeros = [0u8; 8192];
        let mut filled = 0;
        while filled < n {
            let chunk = std::cmp::min(zeros.len(), n - filled);
            buf.put_slice(&zeros[..chunk]);
            filled += chunk;
        }
        self.left -= n as u64;
        std::task::Poll::Ready(Ok(()))
    }
}

#[cfg(unix)]
fn zero_digest(len: u64) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    let zeros = [0u8; 8192];
    let mut left = len;
    while left > 0 {
        let n = std::cmp::min(left, zeros.len() as u64) as usize;
        hasher.update(&zeros[..n]);
        left -= n as u64;
    }
    hasher.finalize().into()
}
