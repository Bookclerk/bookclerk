//! A plugin's own `[[databases]]`, served by the real sqlite guest to a
//! workerd guest in each way a host starts one: the control plane's
//! registries, the deployment reconciler, and a single spawn.

use std::sync::Arc;

use bookclerk_config::Config;
use bookclerk_plugin_abi::WebhookRequest;
use tokio::sync::RwLock;

use super::rpc_proxy_like::{
    approve_guest, guest_config, missing_guest, stage_first_party_guest, StagedGuest,
};
use crate::{
    discover_plugins, load_external_database, open_library_store, reconcile_local_deployments,
    AuthorizedLocalPackages, DestinationRegistry, DiscoveredPlugin, HostControlPlane, JobOutcome,
    LiveDeploymentRuntime, PluginDatabases, PluginSession, SessionServices, OPERATOR_ACCOUNT,
};

/// The test plugin's id.
const PLUGIN_ID: &str = "notes";

/// A storage plugin with one database, asked over a webhook and in a job.
const MANIFEST: &str = r#"
api_version = 3
id = "notes"
version = "1.0.0"
runtime = "workerd"
entrypoints = ["storage"]

[workerd]
compatibility_date = "2026-08-01"
main_module = "index.js"
modules_dir = "modules"

[[modules]]
name = "index.js"
path = "index.js"
type = "js"

[triggers]
jobs = ["stream_copy"]

[capabilities.network]
mode = "deny"

[vars]

[[databases]]
binding = "NOTES"

[[settings]]
key = "sender_public_key"
type = "string"

[[webhooks]]
name = "add"
respond = true

[webhooks.signature]
scheme = "ed25519"
header = "x-signature"
public_key_setting = "sender_public_key"
"#;

/// Adds a note to its database, and answers every note it holds.
const MODULE: &str = r#"
import { BookclerkEntrypoint, StorageEntrypoint } from "@bookclerk/plugin-sdk/workerd";

const SCHEMA =
  "CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT NOT NULL)";

async function add(env, note) {
  if (!env.NOTES) return "no database";
  await env.NOTES.prepare("INSERT INTO notes (body) VALUES (?)").bind({ kind: "text", value: note }).run();
  const rows = await env.NOTES.prepare("SELECT body FROM notes ORDER BY id").all();
  return rows.results.map((row) => row.body.value).join(",");
}

export class Storage extends StorageEntrypoint {
  async head() {
    return null;
  }
  async list() {
    return { objects: [] };
  }
}

export default class Notes extends BookclerkEntrypoint {
  databaseMigrations() {
    return [{ id: "notes-v1", operations: [{ kind: "schema", value: SCHEMA }] }];
  }
  async webhookRequest(request) {
    return new Response(await add(this.env, new TextDecoder().decode(request.body)));
  }
  async job(job) {
    return { message: await add(this.env, job.json().to), bytesCopied: 0 };
  }
}
"#;

/// Installs the sqlite guest and the test plugin with `module` in one files
/// directory, and approves both. `None` when the sqlite guest is not built.
fn install(module: &str) -> Option<(StagedGuest, Config, DiscoveredPlugin)> {
    let Some(staged) = stage_first_party_guest("sqlite") else {
        missing_guest("bookclerk-plugin-database-sqlite");
        return None;
    };
    let config = guest_config(&staged, "sqlite", None);
    approve_guest(&config, &staged.plugin);
    let plugins = config.paths().files_dir.join("plugins");
    std::fs::create_dir_all(plugins.join("notes/modules")).expect("install dir");
    std::fs::rename(&staged.plugin.root, plugins.join("sqlite")).expect("sqlite install");
    std::fs::write(plugins.join("notes/plugin.toml"), MANIFEST).expect("plugin.toml");
    std::fs::write(plugins.join("notes/modules/index.js"), module).expect("index.js");
    let plugin = discover_plugins(&config)
        .expect("discover")
        .into_iter()
        .find(|found| found.manifest.id == PLUGIN_ID)
        .expect("the plugin");
    approve_guest(&config, &plugin);
    Some((staged, config, plugin))
}

/// Has the guest add `note` in a webhook call.
async fn add(session: &PluginSession, note: &str) -> String {
    let answer = session
        .respond_webhook(WebhookRequest {
            name: "add".into(),
            body: note.as_bytes().to_vec(),
            ..WebhookRequest::default()
        })
        .await
        .expect("answer");
    String::from_utf8(answer.body).expect("text")
}

/// Has the guest behind `destinations` add `call` in a webhook call and
/// `job` in a `stream_copy` job.
async fn add_both(destinations: &DestinationRegistry, call: &str, job: &str) -> [String; 2] {
    let handle = destinations
        .require_plugin_session(PLUGIN_ID, OPERATOR_ACCOUNT)
        .expect("the plugin is loaded");
    let held = handle.lend().await.expect("a session");
    let in_call = add(&held.session, call).await;
    let outcome = held
        .session
        .stream_copy(job, "unused", job)
        .await
        .expect("the job runs");
    let JobOutcome::Completed { message, .. } = outcome else {
        panic!("the job did not complete: {outcome:?}");
    };
    [in_call, message]
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_host_start_hands_a_guest_its_database() {
    let _dek = crate::PROCESS_DEK_TEST_LOCK.lock().await;
    let _live = crate::authority::test_live_lock();
    let Some((_staged, mut config, _)) = install(MODULE) else {
        return;
    };
    let registry = load_external_database(&config).await.expect("sqlite");
    let database = registry.active().expect("the sqlite guest");
    database.bind_runtime_config(&mut config);
    let store = open_library_store(&config, &registry)
        .await
        .expect("library");
    let host: HostControlPlane =
        crate::open_host_control_plane_with_store(&config, registry, store.clone())
            .await
            .expect("control plane");
    let destinations = host.load_destinations().await.expect("destinations");
    assert_eq!(add_both(&destinations, "a", "b").await, ["a", "a,b"]);
    drop(destinations);

    // The registry of a library that moved here names its old folder.
    let recorded = store.list_plugin_databases(None).await.expect("registry");
    let [row] = recorded.as_slice() else {
        panic!("one database: {recorded:?}");
    };
    assert!(row.unit_ref.starts_with("plugin-databases/"), "{row:?}");
    store
        .rebind_plugin_database(
            &row.plugin_id,
            &row.binding,
            &row.adapter_plugin_key,
            &row.backend_kind,
            &format!("/proc/moved-away/{}", row.unit_ref),
        )
        .await
        .expect("an absolute path from an older build");

    let destinations = Arc::new(RwLock::new(DestinationRegistry::default()));
    let runtime = LiveDeploymentRuntime::new(
        Arc::new(RwLock::new(config.clone())),
        Arc::new(RwLock::new(store.clone())),
        Arc::new(RwLock::new(bookclerk_source::SourceRegistry::new())),
        Arc::new(RwLock::new(
            bookclerk_integrations::IntegrationRegistry::new(),
        )),
        Arc::clone(&destinations),
    );
    runtime.set_plugin_databases(database);
    reconcile_local_deployments(
        &store,
        &config,
        host.node_id(),
        &AuthorizedLocalPackages::default(),
        &runtime,
    )
    .await
    .expect("reconcile");
    let destinations = destinations.read().await;
    assert_eq!(
        add_both(&destinations, "c", "d").await,
        ["a,b,c", "a,b,c,d"],
        "a guest started again finds what the last one kept"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_guest_whose_database_cannot_open_does_not_start() {
    let _live = crate::authority::test_live_lock();
    let Some((_staged, config, plugin)) =
        install(&MODULE.replace("CREATE TABLE", "CREATE NOTHING"))
    else {
        return;
    };
    let registry = load_external_database(&config).await.expect("sqlite");
    let store = open_library_store(&config, &registry)
        .await
        .expect("library");
    let spawn = |databases| {
        let services = SessionServices {
            databases,
            ..SessionServices::default()
        };
        PluginSession::spawn_with(
            &plugin,
            &config,
            serde_json::json!({}),
            OPERATOR_ACCOUNT,
            &[],
            services,
        )
    };
    let database = registry.active().expect("the sqlite guest");
    let Err(err) = spawn(Some(PluginDatabases::new(database, store))).await else {
        panic!("the guest started without its database");
    };
    let err = err.to_string();
    assert!(err.contains("could not open its own databases"), "{err}");
    assert!(err.contains("NOTES"), "{err}");

    // A start that serves no databases at all leaves the binding out.
    let session = spawn(None).await.expect("spawn");
    assert_eq!(add(&session, "a").await, "no database");
}
