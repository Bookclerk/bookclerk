//! What a plugin keeps across a restart of the plugin and the host.
//!
//! `fixtures/durable-state` stores a value in its `[[kv_namespaces]]` and in
//! its `[[databases]]` binding. Each round opens a host on the same files
//! directory the way the daemon does: the packaged `sqlite` guest for the
//! library and for the plugin's own database, the fixture in a jailed
//! workerd isolate, and a `stream_copy` job lent both bindings. Then
//! everything of that round stops, and the next one must find both values
//! and none of the isolate's memory.

// Test code: unwrap/expect are the assertions here.
#![allow(clippy::expect_used, clippy::unwrap_used)]

#[path = "native_gateway/harness.rs"]
mod ng_harness;
#[path = "support/sqlite_guest.rs"]
mod sqlite;

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use bookclerk_config::{Config, Isolation, Paths};
use bookclerk_plugin_host::{
    consent_request, discover_plugins, open_host_control_plane, JobInvocationLease, JobOutcome,
    PluginGrantStore, OPERATOR_ACCOUNT,
};
use serde_json::{json, Value};

/// The fixture's id in `plugin.toml`.
const PLUGIN_ID: &str = "durable_state";

/// Installs the fixture and approves what its manifest asks for.
fn install_fixture(config: &Config) {
    let files = &config.paths().files_dir;
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/durable-state");
    let root = files.join("plugins").join(PLUGIN_ID);
    std::fs::create_dir_all(root.join("modules")).expect("install dir");
    for file in ["plugin.toml", "modules/index.js", "modules/migrations.json"] {
        std::fs::copy(source.join(file), root.join(file)).expect("fixture copy");
    }
    let plugin = discover_plugins(config)
        .expect("discover")
        .into_iter()
        .find(|found| found.manifest.id == PLUGIN_ID)
        .expect("plugin discovered");
    let mut grants = PluginGrantStore::load(files).expect("load grants");
    grants.upsert(consent_request(&plugin.manifest, plugin.plugin_key()));
    grants.save(files).expect("write plugin-grants.json");
}

/// Opens a host on `config`'s files directory, runs one job that stores
/// `value`, and stops the host with every guest it started.
///
/// # Returns
///
/// What the bindings and the isolate's memory held before the job stored
/// `value`.
async fn round(config: &Config, value: &str) -> Value {
    let cp = tokio::time::timeout(ng_harness::SPAWN_TIMEOUT, open_host_control_plane(config))
        .await
        .unwrap_or_else(|_| ng_harness::fail_deadline("opening the host timed out"))
        .expect("host control plane");
    let destinations = tokio::time::timeout(ng_harness::SPAWN_TIMEOUT, cp.load_destinations())
        .await
        .unwrap_or_else(|_| ng_harness::fail_deadline("spawn timed out"))
        .expect("destinations");
    let handle = destinations
        .require_plugin_session(PLUGIN_ID, OPERATOR_ACCOUNT)
        .expect("the fixture is loaded");
    let held = handle.lend().await.expect("a session");
    let session = &held.session;
    let pid = session.guest_pid().expect("guest pid");
    let lease = JobInvocationLease {
        job_id: format!("durable-{value}"),
        attempt: 1,
        generation: 1,
        dedup_key: format!("durable-{value}"),
        deadline_unix_ms: u64::MAX / 2,
        checkpoint: None,
        invocation_sequence: 1,
    };
    let outcome = tokio::time::timeout(
        ng_harness::RPC_TIMEOUT,
        session.stream_copy_with_cancel(
            lease,
            "unused",
            value,
            Arc::new(AtomicBool::new(false)),
            None,
        ),
    )
    .await
    .unwrap_or_else(|_| ng_harness::fail_deadline("the job timed out"))
    .expect("the job runs");
    let JobOutcome::Completed { message, .. } = outcome else {
        panic!("the job did not complete: {outcome:?}");
    };
    drop(held);
    drop(handle);
    drop(destinations);
    drop(cp);
    ng_harness::wait_for_exit(pid).await;
    serde_json::from_str(&message).expect("the job's report")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kv_namespace_and_a_database_outlive_the_plugin_and_the_host() {
    let Some(guest) = sqlite::guest() else {
        return;
    };
    let files = tempfile::tempdir().expect("tempdir");
    let paths = Paths::from_files_dir(files.path().to_path_buf());
    paths.ensure_dirs().expect("files dirs");
    let mut config = Config {
        paths: Some(paths),
        ..Default::default()
    };
    config.plugins.isolation = Isolation::Required;
    sqlite::install(&config.paths().files_dir, &guest);
    install_fixture(&config);

    assert_eq!(
        round(&config, "one").await,
        json!({ "kv": null, "db": [], "memory": null })
    );
    assert_eq!(
        round(&config, "two").await,
        json!({ "kv": "one", "db": ["one"], "memory": null })
    );
    assert_eq!(
        round(&config, "three").await,
        json!({ "kv": "two", "db": ["one", "two"], "memory": null })
    );
}
