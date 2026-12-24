//! What a guest receives under the scopes an operator approved, through a
//! real workerd guest.

// Test code: unwrap/expect are fine here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_plugin_abi::{DomainEvent, EventResult};
use bookclerk_plugin_host::{
    consent_request, discover_plugins, refuse_scopes, PluginGrantStore, PluginSession,
    SessionServices,
};

/// A plugin that listens to downloads and, by name, to finished books.
const MANIFEST: &str = r#"
api_version = 3
id = "listener"
version = "0.1.0"
runtime = "workerd"

[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
modules_dir = "modules"

[[modules]]
name = "index.js"
path = "index.js"
type = "js"

[capabilities.network]
mode = "deny"

[[events.consumers]]
type = "book_acquired"

[[events.consumers]]
type = "progress_finished"
identity = { reason = "Finds whose shelf it is on." }

[[events.producers]]
type = "listener_heard"
"#;

/// Reports what it received, and whether it may know who, as the reason.
const MODULE: &str = r#"
import { BookclerkEntrypoint } from "@bookclerk/plugin-sdk/workerd";

export default class Listener extends BookclerkEntrypoint {
  async event(batch) {
    for (const msg of batch.messages) {
      msg.reject(JSON.stringify({
        body: msg.json(),
        correlationId: msg.correlationId,
        named: this.env.EVENTS.granted("activity.progress.identity:read"),
      }));
    }
  }
}
"#;

/// Starts the plugin without the scopes in `refused`, unjailed: the jail is
/// not what these tests check.
async fn spawn(files: &tempfile::TempDir, refused: &[&str]) -> PluginSession {
    let paths = Paths::from_files_dir(files.path().to_path_buf());
    let install = paths.files_dir.join("plugins").join("listener");
    std::fs::create_dir_all(install.join("modules")).expect("install dir");
    std::fs::write(install.join("plugin.toml"), MANIFEST).expect("plugin.toml");
    std::fs::write(install.join("modules/index.js"), MODULE).expect("index.js");
    let mut config = Config {
        paths: Some(paths),
        ..Config::default()
    };
    config.plugins.isolation = Isolation::Off;
    let plugin = discover_plugins(&config)
        .expect("discover")
        .into_iter()
        .find(|found| found.manifest.id == "listener")
        .expect("the plugin");
    let request = consent_request(&plugin.manifest, plugin.plugin_key());
    let refused = refused.iter().map(|s| s.parse().expect("scope")).collect();
    let mut grants = PluginGrantStore::default();
    grants.upsert(refuse_scopes(request.clone(), &request, &refused).expect("optional"));
    grants.save(&config.paths().files_dir).expect("grants");
    let services = SessionServices {
        event_outbox: Some(store().await),
        ..SessionServices::default()
    };
    PluginSession::spawn_with(
        &plugin,
        &config,
        serde_json::json!({}),
        "shared",
        &[],
        services,
    )
    .await
    .expect("spawn")
}

/// An in-memory library, which is what gives a guest its `EVENTS`.
async fn store() -> bookclerk_library::LibraryStore {
    let db = bookclerk_plugin_database_sqlite::open_memory()
        .await
        .expect("sqlite");
    bookclerk_library::apply_host_schema(&db)
        .await
        .expect("schema");
    bookclerk_library::LibraryStore::from_connection(db)
}

/// A finished book of patron `u1`.
fn finished() -> DomainEvent {
    DomainEvent {
        event_id: "e1".into(),
        event_type: "progress_finished".into(),
        schema_version: 1,
        account_id: "acct".into(),
        correlation_id: "acct-1".into(),
        payload: br#"{"userId":"u1","workId":"w1"}"#.to_vec(),
        ..DomainEvent::default()
    }
}

/// The report the guest gives on [`finished`].
async fn report(session: &PluginSession) -> serde_json::Value {
    let results = session
        .deliver_events(vec![finished()], Default::default())
        .await
        .expect("deliver");
    let [EventResult::Reject { reason }] = results.as_slice() else {
        panic!("the guest reports as a reject: {results:?}");
    };
    serde_json::from_str(reason).expect("json")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_guest_learns_who_it_was_only_when_that_was_approved() {
    let files = tempfile::tempdir().expect("tempdir");
    let session = spawn(&files, &[]).await;
    assert_eq!(
        report(&session).await,
        serde_json::json!({
            "body": { "userId": "u1", "workId": "w1" },
            "correlationId": "acct-1",
            "named": true,
        })
    );

    let files = tempfile::tempdir().expect("tempdir");
    let session = spawn(&files, &["activity.progress.identity:read"]).await;
    assert_eq!(
        report(&session).await,
        serde_json::json!({
            "body": { "workId": "w1" },
            "correlationId": "",
            "named": false,
        })
    );
}

/// An event queued before its scope was turned down does not reach the guest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_event_of_a_refused_scope_is_not_delivered() {
    let files = tempfile::tempdir().expect("tempdir");
    let session = spawn(&files, &["activity.progress:read"]).await;
    let err = session
        .deliver_events(vec![finished()], Default::default())
        .await
        .expect_err("refused");
    assert!(err.to_string().contains("no approved scope"), "{err}");
}
